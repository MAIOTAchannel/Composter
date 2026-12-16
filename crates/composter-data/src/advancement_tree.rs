//! The advancement tree the server sends to the client: parent/child links in the order
//! `AdvancementTree.addAll` builds them, the screen positions of `TreeNodePosition`, and
//! `AdvancementVisibilityEvaluator`.
//!
//! Vanilla loads the data pack in resource order (a `TreeMap` by path), then inserts the
//! advancements into the tree in repeated passes: an advancement whose parent is not yet in the
//! tree waits for the next pass. The children of a node therefore are not simply in id order, and
//! the screen positions depend on that order, so the passes are repeated here.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::datapack;

/// The tree of all advancements. Ids have no namespace.
pub struct Tree {
    children: HashMap<String, Vec<String>>,
    parents: HashMap<String, String>,
    roots: Vec<String>,
    positions: HashMap<String, (f32, f32)>,
    shown: std::collections::HashSet<String>,
}

fn has_display(id: &str) -> bool {
    datapack::advancement(id).is_some_and(|a| !a["display"].is_null())
}

/// The advancement tree, built on first use.
pub fn tree() -> &'static Tree {
    static TREE: OnceLock<Tree> = OnceLock::new();
    TREE.get_or_init(Tree::build)
}

impl Tree {
    fn build() -> Tree {
        let mut pending: Vec<String> = datapack::advancements().keys().cloned().collect();
        pending.sort();
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        let mut parents: HashMap<String, String> = HashMap::new();
        let mut inserted: std::collections::HashSet<String> = Default::default();
        let mut roots = Vec::new();
        while !pending.is_empty() {
            let before = pending.len();
            pending.retain(|id| {
                let parent = datapack::advancement(id)
                    .and_then(|a| a["parent"].as_str())
                    .map(|p| p.strip_prefix("minecraft:").unwrap_or(p).to_owned());
                match parent {
                    Some(parent) => {
                        if !inserted.contains(&parent) {
                            return true;
                        }
                        children.entry(parent.clone()).or_default().push(id.clone());
                        parents.insert(id.clone(), parent);
                    }
                    None => roots.push(id.clone()),
                }
                inserted.insert(id.clone());
                false
            });
            if pending.len() == before {
                break; // A missing parent: vanilla logs the rest and stops.
            }
        }
        let mut tree = Tree {
            children,
            parents,
            roots,
            positions: HashMap::new(),
            shown: Default::default(),
        };
        fn any(tree: &Tree, id: &str) -> bool {
            has_display(id) || tree.children(id).iter().any(|c| any(tree, c))
        }
        tree.shown = tree
            .roots
            .iter()
            .filter(|root| any(&tree, root))
            .cloned()
            .collect();
        let displayed: Vec<String> = tree
            .roots
            .iter()
            .filter(|id| has_display(id))
            .cloned()
            .collect();
        for root in displayed {
            tree.position_tree(&root);
        }
        tree
    }

    /// The children of `id` in tree order.
    pub fn children(&self, id: &str) -> &[String] {
        self.children.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn parent(&self, id: &str) -> Option<&str> {
        self.parents.get(id).map(String::as_str)
    }

    /// Every advancement without a parent, in insertion order.
    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    /// The root of the tree `id` is in.
    pub fn root_of<'a>(&'a self, id: &'a str) -> &'a str {
        let mut at = id;
        while let Some(parent) = self.parents.get(at) {
            at = parent;
        }
        at
    }

    /// Whether any advancement of the tree rooted at `root` has a display (the recipe
    /// advancements have none, so the client never learns about them).
    pub fn is_shown(&self, root: &str) -> bool {
        self.shown.contains(root)
    }

    /// The `(x, y)` the screen draws a displayed advancement at (`(0, 0)` for the others).
    pub fn position(&self, id: &str) -> (f32, f32) {
        self.positions.get(id).copied().unwrap_or((0.0, 0.0))
    }

    fn position_tree(&mut self, root: &str) {
        let mut arena: Vec<Pos> = Vec::new();
        let top = self.build_pos(&mut arena, root, None, None, 1, 0);
        first_walk(&mut arena, top);
        let start = arena[top].y;
        let min = second_walk(&mut arena, top, 0.0, 0, start);
        if min < 0.0 {
            third_walk(&mut arena, top, -min);
        }
        for node in &arena {
            self.positions
                .insert(node.id.clone(), (node.x as f32, node.y));
        }
    }

    fn build_pos(
        &self,
        arena: &mut Vec<Pos>,
        id: &str,
        parent: Option<usize>,
        prev: Option<usize>,
        child_index: i32,
        depth: i32,
    ) -> usize {
        let me = arena.len();
        arena.push(Pos {
            id: id.to_owned(),
            parent,
            prev,
            child_index,
            children: Vec::new(),
            ancestor: me,
            thread: None,
            x: depth,
            y: -1.0,
            modv: 0.0,
            change: 0.0,
            shift: 0.0,
        });
        let mut previous = None;
        for child in self.children(id) {
            previous = self.add_child(arena, me, child, previous);
        }
        me
    }

    /// `TreeNodePosition.addChild`: advancements without display are skipped over.
    fn add_child(
        &self,
        arena: &mut Vec<Pos>,
        this: usize,
        id: &str,
        mut previous: Option<usize>,
    ) -> Option<usize> {
        if has_display(id) {
            let index = arena[this].children.len() as i32 + 1;
            let depth = arena[this].x + 1;
            let node = self.build_pos(arena, id, Some(this), previous, index, depth);
            arena[this].children.push(node);
            Some(node)
        } else {
            for grandchild in self.children(id) {
                previous = self.add_child(arena, this, grandchild, previous);
            }
            previous
        }
    }
}

/// `TreeNodePosition` in an arena.
struct Pos {
    id: String,
    parent: Option<usize>,
    prev: Option<usize>,
    child_index: i32,
    children: Vec<usize>,
    ancestor: usize,
    thread: Option<usize>,
    x: i32,
    y: f32,
    modv: f32,
    change: f32,
    shift: f32,
}

fn previous_or_thread(a: &[Pos], n: usize) -> Option<usize> {
    a[n].thread.or_else(|| a[n].children.first().copied())
}

fn next_or_thread(a: &[Pos], n: usize) -> Option<usize> {
    a[n].thread.or_else(|| a[n].children.last().copied())
}

fn first_walk(a: &mut Vec<Pos>, n: usize) {
    if a[n].children.is_empty() {
        a[n].y = a[n].prev.map_or(0.0, |p| a[p].y + 1.0);
        return;
    }
    let children = a[n].children.clone();
    let mut default_ancestor: Option<usize> = None;
    for &child in &children {
        first_walk(a, child);
        default_ancestor = Some(apportion(a, child, default_ancestor.unwrap_or(child)));
    }
    execute_shifts(a, n);
    let first = children[0];
    let last = children[children.len() - 1];
    let midpoint = (a[first].y + a[last].y) / 2.0;
    match a[n].prev {
        Some(p) => {
            a[n].y = a[p].y + 1.0;
            a[n].modv = a[n].y - midpoint;
        }
        None => a[n].y = midpoint,
    }
}

fn second_walk(a: &mut Vec<Pos>, n: usize, mod_sum: f32, depth: i32, mut min: f32) -> f32 {
    a[n].y += mod_sum;
    a[n].x = depth;
    if a[n].y < min {
        min = a[n].y;
    }
    let children = a[n].children.clone();
    let own = a[n].modv;
    for child in children {
        min = second_walk(a, child, mod_sum + own, depth + 1, min);
    }
    min
}

fn third_walk(a: &mut Vec<Pos>, n: usize, offset: f32) {
    a[n].y += offset;
    for child in a[n].children.clone() {
        third_walk(a, child, offset);
    }
}

fn execute_shifts(a: &mut [Pos], n: usize) {
    let mut shift = 0.0f32;
    let mut change = 0.0f32;
    for i in (0..a[n].children.len()).rev() {
        let child = a[n].children[i];
        a[child].y += shift;
        a[child].modv += shift;
        change += a[child].change;
        shift += a[child].shift + change;
    }
}

fn apportion(a: &mut [Pos], this: usize, mut default_ancestor: usize) -> usize {
    let Some(prev) = a[this].prev else {
        return default_ancestor;
    };
    let parent = a[this].parent.expect("a node with a sibling has a parent");
    let mut vir = this;
    let mut vor = this;
    let mut vil = prev;
    let mut vol = a[parent].children[0];
    let mut sir = a[this].modv;
    let mut sor = a[this].modv;
    let mut sil = a[vil].modv;
    let mut sol = a[vol].modv;
    while next_or_thread(a, vil).is_some() && previous_or_thread(a, vir).is_some() {
        let (Some(nvil), Some(nvir), Some(nvol), Some(nvor)) = (
            next_or_thread(a, vil),
            previous_or_thread(a, vir),
            previous_or_thread(a, vol),
            next_or_thread(a, vor),
        ) else {
            break;
        };
        (vil, vir, vol, vor) = (nvil, nvir, nvol, nvor);
        a[vor].ancestor = this;
        let shift = a[vil].y + sil - (a[vir].y + sir) + 1.0;
        if shift > 0.0 {
            let ancestor = get_ancestor(a, vil, this, default_ancestor);
            move_subtree(a, ancestor, this, shift);
            sir += shift;
            sor += shift;
        }
        sil += a[vil].modv;
        sir += a[vir].modv;
        sol += a[vol].modv;
        sor += a[vor].modv;
    }
    if next_or_thread(a, vil).is_some() && next_or_thread(a, vor).is_none() {
        a[vor].thread = next_or_thread(a, vil);
        a[vor].modv += sil - sor;
    } else {
        if previous_or_thread(a, vir).is_some() && previous_or_thread(a, vol).is_none() {
            a[vol].thread = previous_or_thread(a, vir);
            a[vol].modv += sir - sol;
        }
        default_ancestor = this;
    }
    default_ancestor
}

fn move_subtree(a: &mut [Pos], left: usize, right: usize, shift: f32) {
    let subtrees = (a[right].child_index - a[left].child_index) as f32;
    if subtrees != 0.0 {
        a[right].change -= shift / subtrees;
        a[left].change += shift / subtrees;
    }
    a[right].shift += shift;
    a[right].y += shift;
    a[right].modv += shift;
}

fn get_ancestor(a: &[Pos], node: usize, other: usize, default_ancestor: usize) -> usize {
    let ancestor = a[node].ancestor;
    let siblings = a[other].parent.map(|p| &a[p].children);
    if siblings.is_some_and(|s| s.contains(&ancestor)) {
        ancestor
    } else {
        default_ancestor
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Show,
    Hide,
    NoChange,
}

/// `AdvancementVisibilityEvaluator.evaluateVisibility` for the tree of `id`: calls `output` with
/// every advancement of that tree and whether the client should know it. Children are reported
/// before their parent (post-order), like vanilla.
pub fn evaluate_visibility(
    id: &str,
    is_done: &dyn Fn(&str) -> bool,
    output: &mut dyn FnMut(&str, bool),
) {
    let tree = tree();
    let root = tree.root_of(id);
    let mut stack = vec![Rule::NoChange; 3];
    visit(tree, root, &mut stack, is_done, output);
}

fn visit(
    tree: &Tree,
    id: &str,
    stack: &mut Vec<Rule>,
    is_done: &dyn Fn(&str) -> bool,
    output: &mut dyn FnMut(&str, bool),
) -> bool {
    let self_done = is_done(id);
    let rule = if !has_display(id) {
        Rule::Hide
    } else if self_done {
        Rule::Show
    } else if datapack::advancement(id).is_some_and(|a| a["display"]["hidden"].as_bool() == Some(true)) {
        Rule::Hide
    } else {
        Rule::NoChange
    };
    let mut self_or_descendant_done = self_done;
    stack.push(rule);
    for child in tree.children(id) {
        self_or_descendant_done |= visit(tree, child, stack, is_done, output);
    }
    let visible = self_or_descendant_done || {
        // `peek(0..=2)`: this node and its two nearest ascendants.
        let mut seen = false;
        let mut found = false;
        for rule in stack.iter().rev().take(3) {
            match rule {
                Rule::Show => {
                    seen = true;
                    found = true;
                    break;
                }
                Rule::Hide => {
                    found = true;
                    break;
                }
                Rule::NoChange => {}
            }
        }
        found && seen
    };
    stack.pop();
    output(id, visible);
    self_or_descendant_done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_has_the_vanilla_roots_and_links() {
        let tree = tree();
        for root in ["story/root", "nether/root", "end/root", "adventure/root", "husbandry/root", "recipes/root"] {
            assert!(tree.roots().iter().any(|r| r == root), "{root}");
        }
        assert_eq!(tree.parent("story/mine_stone"), Some("story/root"));
        assert_eq!(tree.root_of("story/enter_the_nether"), "story/root");
        assert_eq!(tree.children("story/mine_stone"), ["story/upgrade_tools"]);
    }

    #[test]
    fn positions_start_at_the_root_and_grow_to_the_right() {
        let tree = tree();
        assert_eq!(tree.position("story/root"), (0.0, tree.position("story/root").1));
        assert_eq!(tree.position("story/mine_stone").0, 1.0);
        assert_eq!(tree.position("story/upgrade_tools").0, 2.0);
        // A linear chain stays on the root's row.
        assert_eq!(tree.position("story/mine_stone").1, tree.position("story/root").1);
        // No node sits above the first row.
        for (id, _) in datapack::advancements() {
            assert!(tree.position(id).1 >= 0.0, "{id}");
        }
    }

    #[test]
    fn visibility_shows_done_nodes_and_two_levels_below() {
        let done = |id: &str| id == "story/root";
        let mut shown = Vec::new();
        evaluate_visibility("story/mine_stone", &done, &mut |id, visible| {
            if visible {
                shown.push(id.to_owned());
            }
        });
        shown.sort();
        // The root, its children and grandchildren, not further.
        assert!(shown.contains(&"story/root".to_owned()));
        assert!(shown.contains(&"story/mine_stone".to_owned()));
        assert!(shown.contains(&"story/upgrade_tools".to_owned()));
        assert!(!shown.contains(&"story/smelt_iron".to_owned()));
        // Nothing done: the whole tree stays hidden.
        let mut any = false;
        evaluate_visibility("story/root", &|_| false, &mut |_, visible| any |= visible);
        assert!(!any);
    }
}
