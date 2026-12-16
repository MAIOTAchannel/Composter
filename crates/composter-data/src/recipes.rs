//! Crafting and cooking recipes from `data/minecraft/recipe` (`data/recipes.bin`, magic
//! `MCSR`).
//!
//! Layout after the header: crafting recipe count `u32`, per recipe name (`u8` length +
//! UTF-8, with `minecraft:`), kind `u8` (0 shaped, 1 shapeless), width `u8`, height `u8`
//! (0 for shapeless), cell count `u8`, cells as `u32` item set indexes (`u32::MAX` = empty
//! cell; row-major for shaped recipes), result item `u16`, result count `u8`; cooking
//! recipe count `u32`, per recipe name, kind `u8` (0 smelting, 1 blasting, 2 smoking,
//! 3 campfire), ingredient set `u32`, result item `u16`, result count `u8`, cooking time
//! `u16` (ticks), experience `f32`.
//!
//! Crafting recipe ids are the positions in the list sorted by recipe name; that list
//! holds `crafting_shaped` and `crafting_shapeless` only. Not represented: the
//! `crafting_special_*` types (banner duplicate, book cloning, firework rocket/star/fade,
//! map extending, repair, shield decoration), `crafting_transmute` (dyed bundles, shulker
//! boxes), `crafting_dye`, `crafting_imbue`, `crafting_decorated_pot`, smithing
//! (`smithing_transform`, `smithing_trim`), `stonecutting` and `brewing`. Result item
//! components (potions, banners...) are ignored.
//!
//! After the cooking recipes: stonecutting recipes (count `u32`, per recipe name, ingredient
//! item `u16`, result item `u16`, result count `u8`; in recipe name order, which is also the
//! order of the recipes in the `UPDATE_RECIPES` stonecutter list of the Java client) and
//! smithing recipes (count `u32`, per recipe name, kind `u8` (0 `smithing_transform`, 1
//! `smithing_trim`), template, base and addition item set `u32` (`u32::MAX` when the recipe
//! has none), result item `u16` and count `u8` (both 0 for a trim), trim pattern (`u8`
//! length + UTF-8, empty for a transform)).
//!
//! Cooking times are the data pack values; blast furnaces and smokers run these recipes at
//! twice the speed (`predicate/block/fast_cooking`), and campfires use the campfire recipes.
//!
//! Tie-break: when several recipes match a grid, the one with the lowest id (name order)
//! wins. Vanilla iterates a hash map whose order is not specified, so for ambiguous grids
//! (rare: e.g. dyeing variants sharing ingredients) the choice is arbitrary but stable.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::Reader;

static BLOB: &[u8] = include_bytes!("../data/recipes.bin");

/// Shape of a crafting recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipeKind {
    /// Fixed pattern (may be mirrored horizontally); position independent.
    Shaped,
    /// Ingredients in any arrangement.
    Shapeless,
}

/// A crafting table recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    /// Stable numeric id (index in name order).
    pub id: u32,
    /// Resource name, e.g. `minecraft:oak_planks`.
    pub name: &'static str,
    pub kind: RecipeKind,
    /// Pattern size (0 for shapeless recipes).
    pub width: u8,
    pub height: u8,
    /// Accepted item ids per cell (`None`: the cell must be empty); row-major `width x
    /// height` for shaped recipes, the ingredient list for shapeless ones.
    pub ingredients: Vec<Option<&'static [u16]>>,
    pub result_item: u32,
    pub result_count: u8,
}

/// Result of [`match_crafting`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CraftResult {
    pub recipe: u32,
    pub item: u32,
    pub count: u8,
}

/// Kind of cooking recipe (which block cooks it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CookingKind {
    Smelting,
    Blasting,
    Smoking,
    Campfire,
}

/// A furnace/smoker/blast furnace/campfire recipe.
#[derive(Debug, Clone, PartialEq)]
pub struct CookingRecipe {
    pub name: &'static str,
    pub kind: CookingKind,
    /// Accepted item ids (sorted).
    pub ingredient: &'static [u16],
    pub result_item: u32,
    pub result_count: u8,
    /// Cooking time in ticks.
    pub cooking_time: u16,
    pub experience: f32,
}

/// A `stonecutting` recipe: one input item, one result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StonecuttingRecipe {
    pub name: &'static str,
    pub ingredient: u32,
    pub result_item: u32,
    pub result_count: u8,
}

/// What a smithing recipe makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmithingKind {
    /// `smithing_transform`: the base item turns into `item` (components kept).
    Transform { item: u32, count: u8 },
    /// `smithing_trim`: the base item gets an armor trim of this pattern (for example
    /// `minecraft:bolt`); the material comes from the addition item.
    Trim { pattern: &'static str },
}

/// A `smithing_transform` or `smithing_trim` recipe. An ingredient that the recipe does not
/// have is `None` (the slot must then be empty).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmithingRecipe {
    pub name: &'static str,
    pub template: Option<&'static [u16]>,
    pub base: Option<&'static [u16]>,
    pub addition: Option<&'static [u16]>,
    pub kind: SmithingKind,
}

#[derive(Default, Clone)]
struct Tables {
    stonecutting: Vec<StonecuttingRecipe>,
    smithing: Vec<SmithingRecipe>,
    crafting: Vec<Recipe>,
    cooking: Vec<CookingRecipe>,
    cooking_index: HashMap<(CookingKind, u16), usize>,
    /// Recipes added through the mutable registry (name to the recipe book display id).
    custom: HashMap<&'static str, u32>,
}

impl Tables {
    /// Restores the invariants after an edit: crafting ids follow the name order and the cooking lookup is current.
    fn finish(&mut self) {
        self.crafting.sort_by(|a, b| a.name.cmp(b.name));
        for (i, r) in self.crafting.iter_mut().enumerate() {
            r.id = i as u32;
        }
        self.stonecutting.sort_by(|a, b| a.name.cmp(b.name));
        self.smithing.sort_by(|a, b| a.name.cmp(b.name));
        self.cooking.sort_by(|a, b| a.name.cmp(b.name));
        self.cooking_index.clear();
        for (i, r) in self.cooking.iter().enumerate() {
            for item in r.ingredient {
                self.cooking_index.entry((r.kind, *item)).or_insert(i);
            }
        }
    }

    fn has(&self, name: &str) -> bool {
        self.crafting.iter().any(|r| r.name == name)
            || self.cooking.iter().any(|r| r.name == name)
            || self.stonecutting.iter().any(|r| r.name == name)
            || self.smithing.iter().any(|r| r.name == name)
    }
}

/// The recipe tables as the game sees them. They start as the data pack and can be changed at run time
/// (Bukkit's `addRecipe`, `removeRecipe`, `clearRecipes`, `resetRecipes`). A change is staged and published
/// on the next read; published tables are never freed, so slices handed out earlier stay valid.
struct Registry {
    base: &'static Tables,
    published: std::sync::RwLock<&'static Tables>,
    staged: std::sync::Mutex<Option<Tables>>,
    dirty: std::sync::atomic::AtomicBool,
    generation: std::sync::atomic::AtomicU64,
}

fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| {
        let base: &'static Tables = Box::leak(Box::new(parse().unwrap_or_default()));
        Registry {
            base,
            published: std::sync::RwLock::new(base),
            staged: std::sync::Mutex::new(None),
            dirty: std::sync::atomic::AtomicBool::new(false),
            generation: std::sync::atomic::AtomicU64::new(0),
        }
    })
}

fn tables() -> &'static Tables {
    use std::sync::atomic::Ordering;
    let r = registry();
    if r.dirty.load(Ordering::Acquire) {
        let mut staged = r.staged.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut t) = staged.take() {
            t.finish();
            *r.published.write().unwrap_or_else(|e| e.into_inner()) = Box::leak(Box::new(t));
        }
        r.dirty.store(false, Ordering::Release);
    }
    *r.published.read().unwrap_or_else(|e| e.into_inner())
}

fn edit<R>(f: impl FnOnce(&mut Tables) -> R) -> R {
    use std::sync::atomic::Ordering;
    let r = registry();
    let mut staged = r.staged.lock().unwrap_or_else(|e| e.into_inner());
    let t = staged.get_or_insert_with(|| (*r.published.read().unwrap_or_else(|e| e.into_inner())).clone());
    let out = f(t);
    r.generation.fetch_add(1, Ordering::AcqRel);
    r.dirty.store(true, Ordering::Release);
    out
}

fn leak_str(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

fn leak_set(mut items: Vec<u16>) -> &'static [u16] {
    items.sort_unstable();
    items.dedup();
    Box::leak(items.into_boxed_slice())
}

/// Counts every change of the tables; clients and caches rebuild when it moves.
pub fn generation() -> u64 {
    registry().generation.load(std::sync::atomic::Ordering::Acquire)
}

/// Recipe book display ids of added recipes start here (the data pack's displays are below).
const CUSTOM_DISPLAY_BASE: u32 = 1_000_000;

fn next_display_id() -> u32 {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(CUSTOM_DISPLAY_BASE);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Whether any recipe of any kind has this name.
pub fn contains_name(name: &str) -> bool {
    tables().has(name)
}

/// The recipe book display id of a recipe added at run time.
pub fn custom_display_id(name: &str) -> Option<u32> {
    tables().custom.get(name).copied()
}

/// The names of the recipes added at run time, in no particular order.
pub fn custom_names() -> Vec<&'static str> {
    tables().custom.keys().copied().collect()
}

/// The name of the recipe whose run-time display id this is.
pub fn custom_name_of_display(id: u32) -> Option<&'static str> {
    tables().custom.iter().find(|(_, d)| **d == id).map(|(n, _)| *n)
}

/// Whether the data pack's recipe of this name is gone (removed or replaced): its pre-built recipe book
/// display must then not be offered.
pub fn hides_data_pack_recipe(name: &str) -> bool {
    let t = tables();
    t.custom.contains_key(name) || (registry().base.has(name) && !t.has(name))
}

/// A crafting recipe to add.
pub struct NewCrafting {
    pub name: String,
    pub kind: RecipeKind,
    pub width: u8,
    pub height: u8,
    /// Row-major cells for a shaped recipe (`None` = must be empty), the ingredient list for a shapeless one.
    pub ingredients: Vec<Option<Vec<u16>>>,
    pub result_item: u32,
    pub result_count: u8,
}

/// Adds a shaped or shapeless crafting recipe; false when the name is taken or the recipe is malformed.
pub fn add_crafting(new: NewCrafting) -> bool {
    let cells = new.ingredients.len();
    let valid = match new.kind {
        RecipeKind::Shaped => {
            new.width > 0 && new.height > 0 && usize::from(new.width) * usize::from(new.height) == cells && new.width <= 3 && new.height <= 3
        }
        RecipeKind::Shapeless => cells > 0 && cells <= 9,
    } && new.ingredients.iter().flatten().all(|c| !c.is_empty())
        && new.ingredients.iter().any(Option::is_some)
        && new.result_count > 0;
    if !valid {
        return false;
    }
    let mut new = new;
    if new.kind == RecipeKind::Shaped {
        trim_shape(&mut new);
    }
    let id = next_display_id();
    edit(|t| {
        if t.has(&new.name) {
            return false;
        }
        let name = leak_str(&new.name);
        let (width, height) = match new.kind {
            RecipeKind::Shaped => (new.width, new.height),
            RecipeKind::Shapeless => (0, 0),
        };
        t.crafting.push(Recipe {
            id: 0,
            name,
            kind: new.kind,
            width,
            height,
            ingredients: new.ingredients.into_iter().map(|c| c.map(leak_set)).collect(),
            result_item: new.result_item,
            result_count: new.result_count,
        });
        t.custom.insert(name, id);
        true
    })
}

/// Drops the empty border rows and columns of a shaped recipe (vanilla's `ShapedRecipePattern.shrink`).
fn trim_shape(new: &mut NewCrafting) {
    let (w, h) = (usize::from(new.width), usize::from(new.height));
    let used = |x: usize, y: usize| new.ingredients[y * w + x].is_some();
    let rows: Vec<usize> = (0..h).filter(|&y| (0..w).any(|x| used(x, y))).collect();
    let cols: Vec<usize> = (0..w).filter(|&x| (0..h).any(|y| used(x, y))).collect();
    let (Some(&y0), Some(&y1), Some(&x0), Some(&x1)) = (rows.first(), rows.last(), cols.first(), cols.last()) else {
        return;
    };
    let mut cells = Vec::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            cells.push(new.ingredients[y * w + x].take());
        }
    }
    new.ingredients = cells;
    new.width = (x1 - x0 + 1) as u8;
    new.height = (y1 - y0 + 1) as u8;
}
/// A furnace, blast furnace, smoker or campfire recipe to add.
pub struct NewCooking {
    pub name: String,
    pub kind: CookingKind,
    pub ingredient: Vec<u16>,
    pub result_item: u32,
    pub result_count: u8,
    pub cooking_time: u16,
    pub experience: f32,
}

/// Adds a cooking recipe; false when the name is taken or the recipe is empty.
pub fn add_cooking(new: NewCooking) -> bool {
    if new.ingredient.is_empty() || new.result_count == 0 {
        return false;
    }
    let id = next_display_id();
    edit(|t| {
        if t.has(&new.name) {
            return false;
        }
        let name = leak_str(&new.name);
        t.cooking.push(CookingRecipe {
            name,
            kind: new.kind,
            ingredient: leak_set(new.ingredient),
            result_item: new.result_item,
            result_count: new.result_count,
            cooking_time: new.cooking_time,
            experience: new.experience,
        });
        t.custom.insert(name, id);
        true
    })
}

/// Adds a stonecutting recipe; false when the name is taken.
pub fn add_stonecutting(name: &str, ingredient: u32, result_item: u32, result_count: u8) -> bool {
    if result_count == 0 {
        return false;
    }
    let id = next_display_id();
    edit(|t| {
        if t.has(name) {
            return false;
        }
        let name = leak_str(name);
        t.stonecutting.push(StonecuttingRecipe { name, ingredient, result_item, result_count });
        t.custom.insert(name, id);
        true
    })
}

/// Removes the recipe of this name, whatever its kind; false when there is none.
pub fn remove(name: &str) -> bool {
    edit(|t| {
        let before = t.crafting.len() + t.cooking.len() + t.stonecutting.len() + t.smithing.len();
        t.crafting.retain(|r| r.name != name);
        t.cooking.retain(|r| r.name != name);
        t.stonecutting.retain(|r| r.name != name);
        t.smithing.retain(|r| r.name != name);
        t.custom.remove(name);
        t.crafting.len() + t.cooking.len() + t.stonecutting.len() + t.smithing.len() != before
    })
}

/// Removes every recipe (`Server.clearRecipes`).
pub fn clear() {
    edit(|t| *t = Tables::default());
}

/// Restores the data pack's recipes (`Server.resetRecipes`).
pub fn reset() {
    let base = registry().base;
    edit(|t| *t = base.clone());
}

fn parse() -> Option<Tables> {
    let mut r = Reader { data: BLOB, at: 0 };
    r.header(b"MCSR")?;
    let n = r.u32()?;
    let mut crafting = Vec::with_capacity(n as usize);
    for id in 0..n {
        let name = r.str()?;
        let kind = match r.u8()? {
            0 => RecipeKind::Shaped,
            1 => RecipeKind::Shapeless,
            _ => return None,
        };
        let (width, height, cells) = (r.u8()?, r.u8()?, r.u8()?);
        let mut ingredients = Vec::with_capacity(usize::from(cells));
        for _ in 0..cells {
            ingredients.push(match r.u32()? {
                u32::MAX => None,
                set => Some(crate::tags::item_set(set)),
            });
        }
        crafting.push(Recipe {
            id,
            name,
            kind,
            width,
            height,
            ingredients,
            result_item: u32::from(r.u16()?),
            result_count: r.u8()?,
        });
    }
    let n = r.u32()?;
    let mut cooking = Vec::with_capacity(n as usize);
    let mut cooking_index = HashMap::new();
    for i in 0..n as usize {
        let name = r.str()?;
        let kind = match r.u8()? {
            0 => CookingKind::Smelting,
            1 => CookingKind::Blasting,
            2 => CookingKind::Smoking,
            3 => CookingKind::Campfire,
            _ => return None,
        };
        let ingredient = crate::tags::item_set(r.u32()?);
        for item in ingredient {
            cooking_index.entry((kind, *item)).or_insert(i);
        }
        cooking.push(CookingRecipe {
            name,
            kind,
            ingredient,
            result_item: u32::from(r.u16()?),
            result_count: r.u8()?,
            cooking_time: r.u16()?,
            experience: r.f32()?,
        });
    }
    let n = r.u32()?;
    let mut stonecutting = Vec::with_capacity(n as usize);
    for _ in 0..n {
        stonecutting.push(StonecuttingRecipe {
            name: r.str()?,
            ingredient: u32::from(r.u16()?),
            result_item: u32::from(r.u16()?),
            result_count: r.u8()?,
        });
    }
    let n = r.u32()?;
    let mut smithing = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let name = r.str()?;
        let trim = r.u8()? == 1;
        let set = |r: &mut Reader| {
            Some(match r.u32()? {
                u32::MAX => None,
                set => Some(crate::tags::item_set(set)),
            })
        };
        let (template, base, addition) = (set(&mut r)?, set(&mut r)?, set(&mut r)?);
        let (item, count, pattern) = (u32::from(r.u16()?), r.u8()?, r.str()?);
        smithing.push(SmithingRecipe {
            name,
            template,
            base,
            addition,
            kind: if trim {
                SmithingKind::Trim { pattern }
            } else {
                SmithingKind::Transform { item, count }
            },
        });
    }
    (r.at == r.data.len()).then_some(Tables {
        stonecutting,
        smithing,
        crafting,
        cooking,
        cooking_index,
        custom: HashMap::new(),
    })
}

/// All stonecutting recipes in recipe name order.
pub fn stonecutting() -> &'static [StonecuttingRecipe] {
    &tables().stonecutting
}

/// The stonecutting recipes that take `item`, in the order the client lists them
/// (`SelectableRecipe.SingleInputSet.selectByInput`).
pub fn stonecutting_for(item: u32) -> Vec<&'static StonecuttingRecipe> {
    tables()
        .stonecutting
        .iter()
        .filter(|r| r.ingredient == item)
        .collect()
}

/// Whether any stonecutting recipe takes `item` (`acceptsInput`).
pub fn stonecutting_accepts(item: u32) -> bool {
    tables().stonecutting.iter().any(|r| r.ingredient == item)
}

/// All smithing recipes (transforms and trims) in recipe name order.
pub fn smithing() -> &'static [SmithingRecipe] {
    &tables().smithing
}

/// The first smithing recipe whose three ingredients match; `None` for an empty slot is
/// matched only by a recipe without that ingredient.
pub fn find_smithing(
    template: Option<u32>,
    base: Option<u32>,
    addition: Option<u32>,
) -> Option<&'static SmithingRecipe> {
    let fits = |set: Option<&[u16]>, item: Option<u32>| match (set, item) {
        (None, None) => true,
        (Some(set), Some(item)) => accepts(set, item),
        _ => false,
    };
    tables()
        .smithing
        .iter()
        .find(|r| fits(r.template, template) && fits(r.base, base) && fits(r.addition, addition))
}

/// All crafting recipes in id order (for announcing them to clients).
pub fn all() -> &'static [Recipe] {
    &tables().crafting
}

/// Crafting recipe with numeric id `id`.
pub fn get(id: u32) -> Option<&'static Recipe> {
    tables().crafting.get(id as usize)
}

/// Number of crafting recipes.
pub fn count() -> u32 {
    tables().crafting.len() as u32
}

/// Crafting recipe with the resource name `name` (e.g. `minecraft:stick`).
pub fn by_name(name: &str) -> Option<&'static Recipe> {
    let list = &tables().crafting;
    list.binary_search_by(|r| r.name.cmp(name))
        .ok()
        .map(|i| &list[i])
}

/// All cooking recipes (smelting, blasting, smoking, campfire) in recipe name order.
pub fn cooking_recipes() -> &'static [CookingRecipe] {
    &tables().cooking
}

/// The cooking recipe of `kind` that takes `item` as ingredient.
pub fn find_cooking(kind: CookingKind, item: u32) -> Option<&'static CookingRecipe> {
    let t = tables();
    let i = *t.cooking_index.get(&(kind, u16::try_from(item).ok()?))?;
    t.cooking.get(i)
}

fn accepts(set: &[u16], item: u32) -> bool {
    u16::try_from(item).is_ok_and(|id| set.binary_search(&id).is_ok())
}

/// Finds the crafting recipe for a grid of items (row-major, `width * height` cells; 2x2 for
/// the inventory grid, 3x3 for a crafting table). Position independent: the grid is
/// trimmed to its used area first. Shaped recipes also match mirrored. Returns `None` if
/// the grid is empty, has the wrong length or matches no recipe.
pub fn match_crafting(grid: &[Option<u32>], width: usize, height: usize) -> Option<CraftResult> {
    matching_recipe(all(), grid, width, height).map(|r| CraftResult {
        recipe: r.id,
        item: r.result_item,
        count: r.result_count,
    })
}

/// Checks the recipe selected by a client, including mirrored and offset patterns.
pub fn matches_grid(recipe: &Recipe, grid: &[Option<u32>], width: usize, height: usize) -> bool {
    matching_recipe(std::slice::from_ref(recipe), grid, width, height).is_some()
}

fn matching_recipe<'a>(
    candidates: &'a [Recipe],
    grid: &[Option<u32>],
    width: usize,
    height: usize,
) -> Option<&'a Recipe> {
    if width == 0 || height == 0 || Some(grid.len()) != width.checked_mul(height) {
        return None;
    }
    // Bounding box of the non-empty cells.
    let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
    let mut items: Vec<u32> = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if let Some(item) = grid[y * width + x] {
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
                items.push(item);
            }
        }
    }
    if items.is_empty() {
        return None;
    }
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    let cell = |x: usize, y: usize| grid[(y0 + y) * width + x0 + x];
    candidates.iter().find(|r| match r.kind {
        RecipeKind::Shaped => {
            usize::from(r.width) == w
                && usize::from(r.height) == h
                && (shaped_matches(r, w, h, &cell, false) || shaped_matches(r, w, h, &cell, true))
        }
        RecipeKind::Shapeless => r.ingredients.len() == items.len() && shapeless_matches(r, &items),
    })
}

fn shaped_matches(
    r: &Recipe,
    w: usize,
    h: usize,
    cell: &dyn Fn(usize, usize) -> Option<u32>,
    mirrored: bool,
) -> bool {
    for y in 0..h {
        for x in 0..w {
            let px = if mirrored { w - 1 - x } else { x };
            let want = r.ingredients[y * w + px];
            let ok = match (want, cell(x, y)) {
                (None, None) => true,
                (Some(set), Some(item)) => accepts(set, item),
                _ => false,
            };
            if !ok {
                return false;
            }
        }
    }
    true
}

/// Perfect matching between ingredients and items (backtracking; at most 9 each).
fn shapeless_matches(r: &Recipe, items: &[u32]) -> bool {
    fn assign(ings: &[Option<&'static [u16]>], items: &[u32], used: &mut u16) -> bool {
        let Some((first, rest)) = ings.split_first() else {
            return true;
        };
        let Some(set) = first else {
            return false;
        };
        for (i, item) in items.iter().enumerate() {
            if *used >> i & 1 == 0 && accepts(set, *item) {
                *used |= 1 << i;
                if assign(rest, items, used) {
                    return true;
                }
                *used &= !(1 << i);
            }
        }
        false
    }
    items.len() <= 16 && assign(&r.ingredients, items, &mut 0)
}
