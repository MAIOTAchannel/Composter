//! The numeric helpers of the ender dragon that must match the reference bit for bit: the
//! `Mth` sine table and fast `atan2`, `Mth.wrapDegrees`, the flight history ring and the
//! 24 node A* of `EnderDragon.findPath` with the `BinaryHeap` of the path finder.

use std::sync::OnceLock;

fn sin_table() -> &'static [f32; 65536] {
    static TABLE: OnceLock<Box<[f32; 65536]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Box::new([0.0f32; 65536]);
        for (i, v) in table.iter_mut().enumerate() {
            *v = (i as f64 / 10430.378350470453).sin() as f32;
        }
        table
    })
}

/// `Mth.sin`.
pub(super) fn sin(angle: f64) -> f32 {
    sin_table()[((angle * 10430.378350470453) as i64 & 65535) as usize]
}

/// `Mth.cos`.
pub(super) fn cos(angle: f64) -> f32 {
    sin_table()[((angle * 10430.378350470453 + 16384.0) as i64 & 65535) as usize]
}

/// `Mth.wrapDegrees(float)`.
pub(super) fn wrap_degrees(angle: f32) -> f32 {
    let mut a = angle % 360.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

/// `Mth.wrapDegrees(double)`.
pub(super) fn wrap_degrees_f64(angle: f64) -> f64 {
    let mut a = angle % 360.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

/// `Mth.clamp(float, float, float)`.
pub(super) fn clamp(value: f32, min: f32, max: f32) -> f32 {
    if value < min { min } else { value.min(max) }
}

fn fast_inv_sqrt(x: f64) -> f64 {
    let half = 0.5 * x;
    let i = 6_910_469_410_427_058_090_i64 - ((x.to_bits() as i64) >> 1);
    let x = f64::from_bits(i as u64);
    x * (1.5 - half * x * x)
}

fn atan_tables() -> &'static ([f64; 257], [f64; 257]) {
    static T: OnceLock<([f64; 257], [f64; 257])> = OnceLock::new();
    T.get_or_init(|| {
        let mut asin = [0.0; 257];
        let mut cos = [0.0; 257];
        for i in 0..257 {
            let v = i as f64 / 256.0;
            let a = v.asin();
            cos[i] = a.cos();
            asin[i] = a;
        }
        (asin, cos)
    })
}

/// `Mth.atan2` (the table based approximation, not `Math.atan2`).
pub(in crate::game) fn atan2(mut y: f64, mut x: f64) -> f64 {
    let d2 = x * x + y * y;
    if d2.is_nan() {
        return f64::NAN;
    }
    let neg_y = y < 0.0;
    if neg_y {
        y = -y;
    }
    let neg_x = x < 0.0;
    if neg_x {
        x = -x;
    }
    let steep = y > x;
    if steep {
        std::mem::swap(&mut x, &mut y);
    }
    let rinv = fast_inv_sqrt(d2);
    x *= rinv;
    y *= rinv;
    let frac_bias = f64::from_bits(4_805_340_802_404_319_232);
    let yp = frac_bias + y;
    let index = yp.to_bits() as i32 as usize;
    let (asin_tab, cos_tab) = atan_tables();
    let phi = asin_tab[index.min(256)];
    let c_phi = cos_tab[index.min(256)];
    let s_phi = yp - frac_bias;
    let sd = y * c_phi - x * s_phi;
    let d = (6.0 + sd * sd) * sd * 0.166_666_666_666_666_66;
    let mut theta = phi + d;
    if steep {
        theta = std::f64::consts::FRAC_PI_2 - theta;
    }
    if neg_x {
        theta = std::f64::consts::PI - theta;
    }
    if neg_y {
        theta = -theta;
    }
    theta
}

/// `DragonFlightHistory`: 64 samples of the dragon's height and yaw.
#[derive(Debug, Clone)]
pub(in crate::game) struct FlightHistory {
    samples: [(f64, f32); 64],
    head: i32,
}

impl FlightHistory {
    pub(in crate::game) fn new() -> Self {
        Self {
            samples: [(0.0, 0.0); 64],
            head: -1,
        }
    }

    pub(in crate::game) fn record(&mut self, y: f64, yaw: f32) {
        if self.head < 0 {
            self.samples = [(y, yaw); 64];
        }
        self.head += 1;
        if self.head == 64 {
            self.head = 0;
        }
        self.samples[self.head as usize] = (y, yaw);
    }

    pub(in crate::game) fn get(&self, delay: i32) -> (f64, f32) {
        self.samples[((self.head - delay) & 63) as usize]
    }
}

/// One of the 24 flight nodes (`net.minecraft.world.level.pathfinder.Node` reduced to what the
/// dragon uses).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::game) struct Node {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    f: f32,
    g: f32,
    h: f32,
    closed: bool,
    heap_idx: i32,
    came_from: Option<usize>,
}

impl Node {
    pub(in crate::game) fn new(x: i32, y: i32, z: i32) -> Self {
        Self {
            x,
            y,
            z,
            f: 0.0,
            g: 0.0,
            h: 0.0,
            closed: false,
            heap_idx: -1,
            came_from: None,
        }
    }

    pub(in crate::game) fn distance_sqr(&self, other: &Node) -> f32 {
        let (dx, dy, dz) = (
            (other.x - self.x) as f32,
            (other.y - self.y) as f32,
            (other.z - self.z) as f32,
        );
        dx * dx + dy * dy + dz * dz
    }

    fn distance(&self, other: &Node) -> f32 {
        (self.distance_sqr(other) as f64).sqrt() as f32
    }

    fn same_place(&self, other: &Node) -> bool {
        self.x == other.x && self.y == other.y && self.z == other.z
    }
}

/// `Path` of node positions with a cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::game) struct Path {
    nodes: Vec<[i32; 3]>,
    next: usize,
}

impl Path {
    pub(in crate::game) fn is_done(&self) -> bool {
        self.next >= self.nodes.len()
    }

    pub(in crate::game) fn advance(&mut self) {
        self.next += 1;
    }

    pub(in crate::game) fn next_node_pos(&self) -> [i32; 3] {
        self.nodes[self.next]
    }

    #[cfg(test)]
    pub(in crate::game) fn positions(&self) -> &[[i32; 3]] {
        &self.nodes
    }
}

/// The adjacency bit masks of the 24 nodes (`EnderDragon.nodeAdjacency`).
const ADJACENCY: [i32; 24] = [
    6146, 8197, 8202, 16404, 32808, 32848, 65696, 131392, 131712, 263424, 526848, 525313, 1581057,
    3166214, 2138120, 6373424, 4358208, 12910976, 9044480, 9706496, 15216640, 13688832, 11763712,
    8257536,
];

/// The 24 flight nodes of the arena and the A* search over them.
#[derive(Debug, Clone)]
pub(in crate::game) struct FlightNodes {
    nodes: Vec<Node>,
}

impl FlightNodes {
    /// `EnderDragon.findClosestNode()` setup: the three rings around the fight origin at the
    /// column heights `top(x, z)` (the `MOTION_BLOCKING_NO_LEAVES` height).
    pub(in crate::game) fn build(top: &dyn Fn(i32, i32) -> i32) -> Self {
        let mut nodes = Vec::with_capacity(24);
        for i in 0..24i32 {
            let mut y_adjust = 5;
            let mut m = i;
            let (x, z) = if i < 12 {
                let a = 2.0f32 * (-std::f32::consts::PI + (std::f32::consts::PI / 12.0) * m as f32);
                (
                    (60.0f32 * cos(f64::from(a))).floor() as i32,
                    (60.0f32 * sin(f64::from(a))).floor() as i32,
                )
            } else if i < 20 {
                m -= 12;
                let a = 2.0f32 * (-std::f32::consts::PI + (std::f32::consts::PI / 8.0) * m as f32);
                y_adjust += 10;
                (
                    (40.0f32 * cos(f64::from(a))).floor() as i32,
                    (40.0f32 * sin(f64::from(a))).floor() as i32,
                )
            } else {
                m -= 20;
                let a = 2.0f32 * (-std::f32::consts::PI + (std::f32::consts::PI / 4.0) * m as f32);
                (
                    (20.0f32 * cos(f64::from(a))).floor() as i32,
                    (20.0f32 * sin(f64::from(a))).floor() as i32,
                )
            };
            let y = 73.max(top(x, z) + y_adjust);
            nodes.push(Node::new(x, y, z));
        }
        Self { nodes }
    }

    #[cfg(test)]
    pub(in crate::game) fn node(&self, index: usize) -> [i32; 3] {
        let n = &self.nodes[index];
        [n.x, n.y, n.z]
    }

    /// `findClosestNode(x, y, z)`; `crystals_alive` false skips the inner 12 nodes.
    pub(in crate::game) fn closest(&self, x: f64, y: f64, z: f64, crystals_alive: bool) -> usize {
        let mut closest_dist = 10000.0f32;
        let mut closest_index = 0;
        let current = Node::new(x.floor() as i32, y.floor() as i32, z.floor() as i32);
        let start = if crystals_alive { 0 } else { 12 };
        for (i, node) in self.nodes.iter().enumerate().take(24).skip(start) {
            let dist = node.distance_sqr(&current);
            if dist < closest_dist {
                closest_dist = dist;
                closest_index = i;
            }
        }
        closest_index
    }

    /// `EnderDragon.findPath`.
    pub(in crate::game) fn find_path(
        &mut self,
        start: usize,
        end: usize,
        final_node: Option<[i32; 3]>,
        crystals_alive: bool,
    ) -> Option<Path> {
        self.nodes.truncate(24);
        for node in &mut self.nodes {
            node.closed = false;
            node.f = 0.0;
            node.g = 0.0;
            node.h = 0.0;
            node.came_from = None;
            node.heap_idx = -1;
        }
        // Index 24 is the optional final node.
        let final_index = final_node.map(|[x, y, z]| {
            self.nodes.push(Node::new(x, y, z));
            24usize
        });
        let from = start;
        let mut to = end;
        let to_node = self.nodes[to];
        self.nodes[from].g = 0.0;
        let h = self.nodes[from].distance(&self.nodes[to]);
        self.nodes[from].h = h;
        self.nodes[from].f = h;
        let mut heap = Heap::default();
        heap.insert(&mut self.nodes, from);
        let mut closest = from;
        let minimum = if crystals_alive { 0 } else { 12 };
        while !heap.is_empty() {
            let open = heap.pop(&mut self.nodes);
            if self.nodes[open].same_place(&to_node) {
                if let Some(fi) = final_index {
                    self.nodes[fi].came_from = Some(to);
                    to = fi;
                }
                return Some(self.reconstruct(to));
            }
            if self.nodes[open].distance(&self.nodes[to]) < self.nodes[closest].distance(&self.nodes[to])
            {
                closest = open;
            }
            self.nodes[open].closed = true;
            let x_index = open;
            for i in minimum..24 {
                if ADJACENCY[x_index] & (1 << i) > 0 && !self.nodes[i].closed {
                    let tentative = self.nodes[open].g + self.nodes[open].distance(&self.nodes[i]);
                    if self.nodes[i].heap_idx < 0 || tentative < self.nodes[i].g {
                        self.nodes[i].came_from = Some(open);
                        self.nodes[i].g = tentative;
                        let h = self.nodes[i].distance(&self.nodes[to]);
                        self.nodes[i].h = h;
                        if self.nodes[i].heap_idx >= 0 {
                            let cost = self.nodes[i].g + self.nodes[i].h;
                            heap.change_cost(&mut self.nodes, i, cost);
                        } else {
                            self.nodes[i].f = self.nodes[i].g + self.nodes[i].h;
                            heap.insert(&mut self.nodes, i);
                        }
                    }
                }
            }
        }
        if closest == from {
            return None;
        }
        if let Some(fi) = final_index {
            self.nodes[fi].came_from = Some(closest);
            closest = fi;
        }
        Some(self.reconstruct(closest))
    }

    fn reconstruct(&self, to: usize) -> Path {
        let mut list = vec![[self.nodes[to].x, self.nodes[to].y, self.nodes[to].z]];
        let mut at = to;
        while let Some(prev) = self.nodes[at].came_from {
            at = prev;
            list.insert(0, [self.nodes[at].x, self.nodes[at].y, self.nodes[at].z]);
        }
        Path { nodes: list, next: 0 }
    }
}

/// `BinaryHeap` ordered by `Node.f`.
#[derive(Default)]
struct Heap {
    heap: Vec<usize>,
}

impl Heap {
    fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    fn insert(&mut self, nodes: &mut [Node], node: usize) {
        nodes[node].heap_idx = self.heap.len() as i32;
        self.heap.push(node);
        let at = self.heap.len() - 1;
        self.up(nodes, at);
    }

    fn pop(&mut self, nodes: &mut [Node]) -> usize {
        let popped = self.heap[0];
        let last = self.heap.pop().expect("non-empty heap");
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.down(nodes, 0);
        }
        nodes[popped].heap_idx = -1;
        popped
    }

    fn change_cost(&mut self, nodes: &mut [Node], node: usize, new_cost: f32) {
        let old = nodes[node].f;
        nodes[node].f = new_cost;
        let at = nodes[node].heap_idx as usize;
        if new_cost < old {
            self.up(nodes, at);
        } else {
            self.down(nodes, at);
        }
    }

    fn up(&mut self, nodes: &mut [Node], mut idx: usize) {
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

    fn down(&mut self, nodes: &mut [Node], mut idx: usize) {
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
                let r = self.heap[right_idx];
                (Some(r), nodes[r].f)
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
                let r = right.expect("right child exists when it is cheaper");
                self.heap[idx] = r;
                nodes[r].heap_idx = idx as i32;
                idx = right_idx;
            }
        }
        self.heap[idx] = node;
        nodes[node].heap_idx = idx as i32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_table_matches_math_within_the_quantisation() {
        for k in 0..64 {
            let a = f64::from(k) * 0.1;
            assert!((f64::from(sin(a)) - a.sin()).abs() < 1.0e-3);
            assert!((f64::from(cos(a)) - a.cos()).abs() < 1.0e-3);
        }
        assert_eq!(sin(0.0), 0.0);
        assert_eq!(cos(0.0), 1.0);
    }

    #[test]
    fn fast_atan2_is_close_to_the_exact_one() {
        for (y, x) in [(1.0, 1.0), (-2.0, 3.0), (5.0, -0.5), (-1.0, -4.0), (0.0, 2.0)] {
            assert!((atan2(y, x) - f64::atan2(y, x)).abs() < 2.0e-5, "{y} {x}");
        }
    }

    #[test]
    fn wrap_degrees_folds_into_half_open_range() {
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(-190.0), 170.0);
        assert_eq!(wrap_degrees(180.0), -180.0);
        assert_eq!(wrap_degrees(-180.0), -180.0);
    }

    #[test]
    fn flight_history_returns_old_samples() {
        let mut h = FlightHistory::new();
        for i in 0..10 {
            h.record(f64::from(i), i as f32);
        }
        assert_eq!(h.get(0).0, 9.0);
        assert_eq!(h.get(5).0, 4.0);
        let mut fresh = FlightHistory::new();
        fresh.record(7.0, 1.0);
        assert_eq!(fresh.get(30), (7.0, 1.0));
    }

    fn nodes() -> FlightNodes {
        FlightNodes::build(&|_, _| 60)
    }

    #[test]
    fn nodes_form_three_rings() {
        let n = nodes();
        assert_eq!(n.node(0), [60, 73, 0]);
        // Outer ring at radius 60, middle at 40 (+10 higher), inner at 20.
        let r = |i: usize| {
            let p = n.node(i);
            f64::from(p[0]).hypot(f64::from(p[2]))
        };
        assert!((r(3) - 60.0).abs() < 2.0);
        assert!((r(13) - 40.0).abs() < 2.0);
        assert!((r(21) - 20.0).abs() < 2.0);
        assert_eq!(n.node(13)[1], 75);
    }

    #[test]
    fn path_follows_adjacency_and_ends_at_the_target() {
        let mut n = nodes();
        let path = n.find_path(0, 5, None, true).unwrap();
        let p = path.positions();
        assert_eq!(p.first().copied(), Some(n.node(0)));
        assert_eq!(p.last().copied(), Some(n.node(5)));
        // Each hop is an allowed edge.
        for w in p.windows(2) {
            let a = (0..24).find(|&i| n.node(i) == w[0]).unwrap();
            let b = (0..24).find(|&i| n.node(i) == w[1]).unwrap();
            assert!(ADJACENCY[a] & (1 << b) != 0, "{a} -> {b}");
        }
        assert!(p.len() >= 2);
    }

    #[test]
    fn path_with_a_final_node_appends_it() {
        let mut n = nodes();
        let path = n.find_path(0, 6, Some([10, 70, 10]), true).unwrap();
        assert_eq!(path.positions().last().copied(), Some([10, 70, 10]));
    }

    #[test]
    fn without_crystals_the_inner_ring_is_not_used() {
        let mut n = nodes();
        let path = n.find_path(12, 17, None, false).unwrap();
        let idx = |p: [i32; 3]| (0..24).find(|&i| n.node(i) == p).unwrap();
        assert!(path.positions().iter().all(|&p| idx(p) >= 12));
        assert!(n.closest(0.0, 80.0, 0.0, false) >= 12);
    }

    #[test]
    fn closest_node_picks_the_nearest() {
        let n = nodes();
        let target = n.node(3);
        assert_eq!(
            n.closest(f64::from(target[0]), f64::from(target[1]), f64::from(target[2]), true),
            3
        );
    }
}
