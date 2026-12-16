//! `PathFinder`: the A* search over the nodes an evaluator produces.

use super::evaluator::{EvalKind, Evaluator};
use super::node::{OpenSet, Path, PathNode, Target};
use super::profile::{PathLevel, PathMob};

/// `PathFinder.FUDGING`.
const FUDGING: f32 = 1.5;

/// One configured pathfinder (`new PathFinder(evaluator, maxVisitedNodes)`).
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct PathFinder {
    pub kind: EvalKind,
    pub max_visited_nodes: i32,
    /// The warden measures path cost on the horizontal plane only (`distanceToXZ`).
    pub horizontal_distance: bool,
}

impl PathFinder {
    pub(in crate::game) fn new(kind: EvalKind, max_visited_nodes: i32) -> Self {
        PathFinder {
            kind,
            max_visited_nodes,
            horizontal_distance: false,
        }
    }

    fn distance(&self, from: [i32; 3], to: [i32; 3]) -> f32 {
        let node = super::node::Node::new(from[0], from[1], from[2]);
        if self.horizontal_distance {
            node.distance_to_xz(to)
        } else {
            node.distance_to(to)
        }
    }

    /// `PathFinder.findPath(region, mob, targets, maxPathLength, reachRange, multiplier)`.
    pub(in crate::game) fn find_path(
        &self,
        level: &dyn PathLevel,
        mob: &PathMob,
        targets: &[[i32; 3]],
        max_path_length: f32,
        reach_range: i32,
        max_visited_multiplier: f32,
    ) -> Option<Path> {
        if targets.is_empty() {
            return None;
        }
        let mut eval = Evaluator::new(level, mob.clone(), self.kind);
        let from = eval.start();
        let mut goals: Vec<Target> = targets
            .iter()
            .map(|&pos| Target::new(eval.target_cell(pos)))
            .collect();
        let mut open = OpenSet::default();
        let from_pos = {
            let n = &eval.nodes[from];
            [n.x, n.y, n.z]
        };
        let h = self.best_h(from_pos, from, &mut goals);
        {
            let n = &mut eval.nodes[from];
            n.g = 0.0;
            n.h = h;
            n.f = h;
        }
        open.insert(&mut eval.nodes, from);
        let mut count = 0;
        let mut reached: Vec<usize> = Vec::new();
        let adjusted = (self.max_visited_nodes as f32 * max_visited_multiplier) as i32;
        let mut neighbors = Vec::with_capacity(32);
        while !open.is_empty() {
            count += 1;
            if count >= adjusted {
                break;
            }
            let current = open.pop(&mut eval.nodes);
            eval.nodes[current].closed = true;
            let current_pos = {
                let n = &eval.nodes[current];
                [n.x, n.y, n.z]
            };
            for (i, goal) in goals.iter_mut().enumerate() {
                let manhattan = super::node::Node::new(current_pos[0], current_pos[1], current_pos[2])
                    .distance_manhattan(goal.pos);
                if manhattan <= reach_range as f32 {
                    goal.reached = true;
                    if !reached.contains(&i) {
                        reached.push(i);
                    }
                }
            }
            if !reached.is_empty() {
                break;
            }
            let from_dist = {
                let n = &eval.nodes[current];
                super::node::Node::new(from_pos[0], from_pos[1], from_pos[2])
                    .distance_to([n.x, n.y, n.z])
            };
            if from_dist >= max_path_length {
                continue;
            }
            eval.neighbors(&mut neighbors, current);
            for &neighbor in &neighbors {
                let neighbor_pos = {
                    let n = &eval.nodes[neighbor];
                    [n.x, n.y, n.z]
                };
                let distance = self.distance(current_pos, neighbor_pos);
                let walked = eval.nodes[current].walked_distance + distance;
                eval.nodes[neighbor].walked_distance = walked;
                let tentative =
                    eval.nodes[current].g + distance + eval.nodes[neighbor].cost_malus;
                if walked < max_path_length
                    && (!eval.nodes[neighbor].in_open_set() || tentative < eval.nodes[neighbor].g)
                {
                    let best_h = self.best_h(neighbor_pos, neighbor, &mut goals) * FUDGING;
                    {
                        let n = &mut eval.nodes[neighbor];
                        n.came_from = Some(current);
                        n.g = tentative;
                        n.h = best_h;
                    }
                    if eval.nodes[neighbor].in_open_set() {
                        let cost = eval.nodes[neighbor].g + eval.nodes[neighbor].h;
                        open.change_cost(&mut eval.nodes, neighbor, cost);
                    } else {
                        eval.nodes[neighbor].f = eval.nodes[neighbor].g + eval.nodes[neighbor].h;
                        open.insert(&mut eval.nodes, neighbor);
                    }
                }
            }
        }
        let reconstruct = |eval: &Evaluator, goal: &Target, reached: bool| -> Option<Path> {
            let mut chain = Vec::new();
            let mut at = goal.best_node;
            while let Some(i) = at {
                let n = &eval.nodes[i];
                chain.push(PathNode {
                    x: n.x,
                    y: n.y,
                    z: n.z,
                    ty: n.ty,
                });
                at = n.came_from;
            }
            chain.reverse();
            Some(Path::new(chain, goal.pos, reached))
        };
        if reached.is_empty() {
            goals
                .iter()
                .filter_map(|goal| reconstruct(&eval, goal, false))
                .min_by(|a, b| {
                    a.dist_to_target()
                        .total_cmp(&b.dist_to_target())
                        .then(a.node_count().cmp(&b.node_count()))
                })
        } else {
            reached
                .iter()
                .filter_map(|&i| reconstruct(&eval, &goals[i], true))
                .min_by_key(Path::node_count)
        }
    }

    fn best_h(&self, from: [i32; 3], node: usize, goals: &mut [Target]) -> f32 {
        let origin = super::node::Node::new(from[0], from[1], from[2]);
        let mut best = f32::MAX;
        for goal in goals {
            let h = origin.distance_to(goal.pos);
            goal.update_best(h, node);
            best = best.min(h);
        }
        best
    }
}
