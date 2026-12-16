//! `Node`, `Target`, `BinaryHeap` and `Path` of the vanilla pathfinder.

use super::path_type::PathType;

/// `net.minecraft.world.level.pathfinder.Node`; nodes live in an arena and refer to each other
/// by index.
#[derive(Clone, Debug)]
pub(in crate::game) struct Node {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub heap_idx: i32,
    pub g: f32,
    pub h: f32,
    pub f: f32,
    pub came_from: Option<usize>,
    pub closed: bool,
    pub walked_distance: f32,
    pub cost_malus: f32,
    pub ty: PathType,
}

impl Node {
    pub(in crate::game) fn new(x: i32, y: i32, z: i32) -> Self {
        Node {
            x,
            y,
            z,
            heap_idx: -1,
            g: 0.0,
            h: 0.0,
            f: 0.0,
            came_from: None,
            closed: false,
            walked_distance: 0.0,
            cost_malus: 0.0,
            ty: PathType::Blocked,
        }
    }

    pub(in crate::game) fn distance_to(&self, to: [i32; 3]) -> f32 {
        let (xd, yd, zd) = (
            (to[0] - self.x) as f32,
            (to[1] - self.y) as f32,
            (to[2] - self.z) as f32,
        );
        (xd * xd + yd * yd + zd * zd).sqrt()
    }

    pub(in crate::game) fn distance_to_xz(&self, to: [i32; 3]) -> f32 {
        let (xd, zd) = ((to[0] - self.x) as f32, (to[2] - self.z) as f32);
        (xd * xd + zd * zd).sqrt()
    }

    pub(in crate::game) fn distance_manhattan(&self, to: [i32; 3]) -> f32 {
        ((to[0] - self.x).abs() + (to[1] - self.y).abs() + (to[2] - self.z).abs()) as f32
    }

    pub(in crate::game) fn in_open_set(&self) -> bool {
        self.heap_idx >= 0
    }
}

/// `Target`: a goal cell with the best node found next to it.
#[derive(Clone, Debug)]
pub(in crate::game) struct Target {
    pub pos: [i32; 3],
    pub best_heuristic: f32,
    pub best_node: Option<usize>,
    pub reached: bool,
}

impl Target {
    pub(in crate::game) fn new(pos: [i32; 3]) -> Self {
        Target {
            pos,
            best_heuristic: f32::MAX,
            best_node: None,
            reached: false,
        }
    }

    pub(in crate::game) fn update_best(&mut self, heuristic: f32, node: usize) {
        if heuristic < self.best_heuristic {
            self.best_heuristic = heuristic;
            self.best_node = Some(node);
        }
    }
}

/// `BinaryHeap` of the open set, ordered by `f` (ties keep the vanilla sift order).
#[derive(Default)]
pub(in crate::game) struct OpenSet {
    heap: Vec<usize>,
}

impl OpenSet {
    pub(in crate::game) fn clear(&mut self) {
        self.heap.clear();
    }

    pub(in crate::game) fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    pub(in crate::game) fn insert(&mut self, nodes: &mut [Node], node: usize) {
        debug_assert!(nodes[node].heap_idx < 0, "node already in the open set");
        self.heap.push(node);
        let at = self.heap.len() - 1;
        nodes[node].heap_idx = at as i32;
        self.up_heap(nodes, at);
    }

    pub(in crate::game) fn pop(&mut self, nodes: &mut [Node]) -> usize {
        let popped = self.heap[0];
        let last = self.heap.pop().expect("pop from an empty open set");
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.down_heap(nodes, 0);
        }
        nodes[popped].heap_idx = -1;
        popped
    }

    pub(in crate::game) fn change_cost(&mut self, nodes: &mut [Node], node: usize, cost: f32) {
        let old = nodes[node].f;
        nodes[node].f = cost;
        let at = nodes[node].heap_idx as usize;
        if cost < old {
            self.up_heap(nodes, at);
        } else {
            self.down_heap(nodes, at);
        }
    }

    fn up_heap(&mut self, nodes: &mut [Node], mut idx: usize) {
        let node = self.heap[idx];
        let cost = nodes[node].f;
        while idx > 0 {
            let parent_idx = (idx - 1) >> 1;
            let parent = self.heap[parent_idx];
            if cost >= nodes[parent].f {
                break;
            }
            self.heap[idx] = parent;
            nodes[parent].heap_idx = idx as i32;
            idx = parent_idx;
        }
        self.heap[idx] = node;
        nodes[node].heap_idx = idx as i32;
    }

    fn down_heap(&mut self, nodes: &mut [Node], mut idx: usize) {
        let node = self.heap[idx];
        let cost = nodes[node].f;
        loop {
            let left_idx = 1 + (idx << 1);
            let right_idx = left_idx + 1;
            if left_idx >= self.heap.len() {
                break;
            }
            let left = self.heap[left_idx];
            let left_cost = nodes[left].f;
            let (right, right_cost) = if right_idx >= self.heap.len() {
                (None, f32::INFINITY)
            } else {
                let right = self.heap[right_idx];
                (Some(right), nodes[right].f)
            };
            if left_cost < right_cost {
                if left_cost >= cost {
                    break;
                }
                self.heap[idx] = left;
                nodes[left].heap_idx = idx as i32;
                idx = left_idx;
            } else {
                if right_cost >= cost {
                    break;
                }
                let right = right.expect("right child");
                self.heap[idx] = right;
                nodes[right].heap_idx = idx as i32;
                idx = right_idx;
            }
        }
        self.heap[idx] = node;
        nodes[node].heap_idx = idx as i32;
    }
}

/// The part of a [`Node`] a finished path keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::game) struct PathNode {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub ty: PathType,
}

impl PathNode {
    pub(in crate::game) fn pos(&self) -> [i32; 3] {
        [self.x, self.y, self.z]
    }
}

/// `net.minecraft.world.level.pathfinder.Path`.
#[derive(Clone, Debug)]
pub(in crate::game) struct Path {
    nodes: Vec<PathNode>,
    next: usize,
    target: [i32; 3],
    dist_to_target: f32,
    reached: bool,
}

impl Path {
    pub(in crate::game) fn new(nodes: Vec<PathNode>, target: [i32; 3], reached: bool) -> Self {
        let dist_to_target = nodes.last().map_or(f32::MAX, |n| {
            ((target[0] - n.x).abs() + (target[1] - n.y).abs() + (target[2] - n.z).abs()) as f32
        });
        Path {
            nodes,
            next: 0,
            target,
            dist_to_target,
            reached,
        }
    }

    pub(in crate::game) fn advance(&mut self) {
        self.next += 1;
    }

    pub(in crate::game) fn not_started(&self) -> bool {
        self.next == 0
    }

    pub(in crate::game) fn is_done(&self) -> bool {
        self.next >= self.nodes.len()
    }

    pub(in crate::game) fn end_node(&self) -> Option<&PathNode> {
        self.nodes.last()
    }

    pub(in crate::game) fn node(&self, index: usize) -> &PathNode {
        &self.nodes[index]
    }

    pub(in crate::game) fn nodes(&self) -> &[PathNode] {
        &self.nodes
    }

    pub(in crate::game) fn truncate_nodes(&mut self, index: usize) {
        self.nodes.truncate(index);
    }

    pub(in crate::game) fn replace_node(&mut self, index: usize, with: PathNode) {
        self.nodes[index] = with;
    }

    pub(in crate::game) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub(in crate::game) fn next_index(&self) -> usize {
        self.next
    }

    pub(in crate::game) fn set_next_index(&mut self, index: usize) {
        self.next = index;
    }

    pub(in crate::game) fn next_node(&self) -> &PathNode {
        &self.nodes[self.next]
    }

    pub(in crate::game) fn previous_node(&self) -> Option<&PathNode> {
        (self.next > 0).then(|| &self.nodes[self.next - 1])
    }

    /// `Path.getEntityPosAtNode`: the node centre for a mob of the given width.
    pub(in crate::game) fn entity_pos_at(&self, width: f64, index: usize) -> [f64; 3] {
        let node = &self.nodes[index];
        let half = f64::from((width as f32 + 1.0).floor() as i32) * 0.5;
        [f64::from(node.x) + half, f64::from(node.y), f64::from(node.z) + half]
    }

    pub(in crate::game) fn next_entity_pos(&self, width: f64) -> [f64; 3] {
        self.entity_pos_at(width, self.next)
    }

    pub(in crate::game) fn same_as(&self, other: &Path) -> bool {
        self.nodes == other.nodes
    }

    pub(in crate::game) fn can_reach(&self) -> bool {
        self.reached
    }

    pub(in crate::game) fn target(&self) -> [i32; 3] {
        self.target
    }

    pub(in crate::game) fn dist_to_target(&self) -> f32 {
        self.dist_to_target
    }
}
