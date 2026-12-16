//! The mutable recipe registry. One test function: the registry is process-wide state.

use composter_data::recipes::{self, CookingKind, NewCooking, NewCrafting, RecipeKind};
use composter_data::{items, recipe_book};

fn item(name: &str) -> u32 {
    items::id(&format!("minecraft:{name}")).unwrap()
}

#[test]
fn recipes_can_be_added_removed_cleared_and_reset() {
    let base = recipes::count();
    let before = recipe_book::update_recipes().into_owned();
    // A bump with unchanged tables must reproduce the data pack's UPDATE_RECIPES byte for byte.
    recipes::reset();
    assert_eq!(recipe_book::update_recipes().into_owned(), before, "the rebuilt stonecutter list differs from the data pack's");
    // The encoder agrees with the generated displays for a data pack recipe.

    // Re-adding a data pack recipe under another name must encode exactly as the generated display does.
    let ladder = recipes::by_name("minecraft:ladder").unwrap().clone();
    let cells: Vec<Option<Vec<u16>>> = ladder.ingredients.iter().map(|c| c.map(<[u16]>::to_vec)).collect();
    assert!(recipes::add_crafting(NewCrafting {
        name: "test:ladder".into(),
        kind: RecipeKind::Shaped,
        width: ladder.width,
        height: ladder.height,
        ingredients: cells,
        result_item: ladder.result_item,
        result_count: ladder.result_count,
    }));
    let mine = recipe_book::displays("test:ladder").unwrap().remove(0).1.into_owned();
    let real = recipe_book::displays("minecraft:ladder").unwrap().remove(0).1.into_owned();
    let skip = |v: &[u8]| v.iter().position(|b| b & 0x80 == 0).unwrap() + 1;
    assert_eq!(mine[skip(&mine)..], real[skip(&real)..], "the encoder differs from the generated display");
    assert!(recipes::remove("test:ladder"));

    // Cooking and stonecutting displays agree with the generated ones apart from the book category.
    let skip = |v: &[u8]| v.iter().position(|b| b & 0x80 == 0).unwrap() + 1;
    let cooking: Vec<_> = recipes::cooking_recipes().to_vec();
    let mut compared = 0;
    for c in &cooking {
        let copy = format!("copy:{}", c.name);
        assert!(recipes::add_cooking(NewCooking {
            name: copy.clone(),
            kind: c.kind,
            ingredient: c.ingredient.to_vec(),
            result_item: c.result_item,
            result_count: c.result_count,
            cooking_time: c.cooking_time,
            experience: c.experience,
        }));
        let mine = recipe_book::displays(&copy).unwrap().remove(0).1.into_owned();
        let Some(mut real) = recipe_book::displays(c.name).map(|mut d| d.remove(0).1.into_owned()) else { continue };
        let (mut mine, mut real) = (mine[skip(&mine)..].to_vec(), real.split_off(skip(&real)));
        if real[1..3] == [6, 0] || c.ingredient.len() > 1 {
            continue; // the data pack names a tag where the encoder lists its items
        }
        // the category follows the group and precedes the requirements flag
        let tail = 3 + 1 + c.ingredient.iter().map(|i| if *i < 128 { 1 } else if *i < 16384 { 2 } else { 3 }).sum::<usize>();
        let (m, r) = (mine.len(), real.len());
        assert!(m >= tail && r >= tail, "{} {m} {r} {tail} {mine:?} {real:?}", c.name);
        mine[m - tail] = 0;
        real[r - tail] = 0;
        real[r - tail - 1] = 0; // the group index
        assert_eq!(mine, real, "cooking display of {} differs", c.name);
        compared += 1;
    }
    assert!(compared > 50, "only {compared} cooking displays compared");
    let cutting: Vec<_> = recipes::stonecutting().to_vec();
    for c in cutting.iter().take(20) {
        let copy = format!("copy:{}", c.name);
        assert!(recipes::add_stonecutting(&copy, c.ingredient, c.result_item, c.result_count));
        let mine = recipe_book::displays(&copy).unwrap().remove(0).1.into_owned();
        let real = recipe_book::displays(c.name).unwrap().remove(0).1.into_owned();
        assert_eq!(mine[skip(&mine)..], real[skip(&real)..], "stonecutter display of {} differs", c.name);
    }
    recipes::reset();

    let dirt = item("dirt") as u16;
    assert!(recipes::add_crafting(NewCrafting {
        name: "test:dirt_diamond".into(),
        kind: RecipeKind::Shaped,
        width: 2,
        height: 1,
        ingredients: vec![Some(vec![dirt]), None],
        result_item: item("diamond"),
        result_count: 3,
    }));
    assert!(!recipes::add_crafting(NewCrafting {
        name: "test:dirt_diamond".into(),
        kind: RecipeKind::Shapeless,
        width: 0,
        height: 0,
        ingredients: vec![Some(vec![dirt])],
        result_item: item("diamond"),
        result_count: 1,
    }));
    assert_eq!(recipes::count(), base + 1);
    let grid = [Some(item("dirt")), None, None, None];
    let m = recipes::match_crafting(&grid, 2, 2).unwrap();
    assert_eq!((m.item, m.count), (item("diamond"), 3));
    assert_eq!(recipes::get(m.recipe).unwrap().name, "test:dirt_diamond");
    assert!(recipes::by_name("minecraft:stick").is_some(), "ids shift but the lookup by name keeps working");
    assert!(recipe_book::known("test:dirt_diamond"));
    let shown = recipe_book::displays("test:dirt_diamond").unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(recipe_book::name_of_display(shown[0].0), Some("test:dirt_diamond"));

    assert!(recipes::add_cooking(NewCooking {
        name: "test:dirt_to_glass".into(),
        kind: CookingKind::Smelting,
        ingredient: vec![dirt],
        result_item: item("glass"),
        result_count: 1,
        cooking_time: 100,
        experience: 0.5,
    }));
    let cook = recipes::find_cooking(CookingKind::Smelting, item("dirt")).unwrap();
    assert_eq!((cook.name, cook.cooking_time, cook.result_item), ("test:dirt_to_glass", 100, item("glass")));
    assert!(recipe_book::displays("test:dirt_to_glass").is_some());

    assert!(recipes::add_stonecutting("test:dirt_slab", item("dirt"), item("oak_slab"), 2));
    assert!(recipes::stonecutting_for(item("dirt")).iter().any(|r| r.name == "test:dirt_slab"));
    assert!(recipe_book::update_recipes().len() > before.len());

    assert!(recipes::remove("test:dirt_diamond"));
    assert!(!recipes::remove("test:dirt_diamond"));
    assert!(recipes::match_crafting(&grid, 2, 2).is_none());
    assert!(recipes::remove("minecraft:stick"));
    assert!(recipes::by_name("minecraft:stick").is_none());
    assert!(!recipe_book::known("minecraft:stick"), "a removed data pack recipe leaves the book");

    recipes::clear();
    assert_eq!(recipes::count(), 0);
    assert!(recipes::cooking_recipes().is_empty() && recipes::stonecutting().is_empty());

    recipes::reset();
    assert_eq!(recipes::count(), base);
    assert!(recipes::by_name("minecraft:stick").is_some());
    assert!(recipe_book::known("minecraft:stick"));
    assert!(!recipe_book::known("test:dirt_to_glass"));
    assert_eq!(recipe_book::update_recipes().into_owned(), before);
}
