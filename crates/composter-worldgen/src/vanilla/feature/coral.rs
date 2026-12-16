//! Features that repeat a nested placed feature along a shape: `coral_tree`, `coral_claw`,
//! `single_block_pillar` and `projected_random_patchy_square` (the basalt pillar cap).

use serde_json::Value;

use super::bu::*;
use super::providers::StateProvider;
use super::{DecoRandom, Env, Placed, Pred, Region, Tags, parse_placed_ref};
use crate::vanilla::provider::IntP;
use crate::vanilla::random::RandomSource;

/// `Util.shuffle`: Fisher-Yates from the end.
fn shuffle<T>(list: &mut [T], random: &mut DecoRandom) {
    let mut i = list.len();
    while i > 1 {
        let j = random.next_int_bound(i as i32) as usize;
        list.swap(i - 1, j);
        i -= 1;
    }
}

pub struct CoralTree {
    feature: Placed,
}

impl CoralTree {
    pub fn parse(v: &Value, _tags: &Tags) -> Option<CoralTree> {
        Some(CoralTree {
            feature: parse_placed_ref(&v["feature"], _tags)?,
        })
    }

    /// `CoralTreeFeature.place`.
    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let mut pos = origin;
        let trunk_height = random.next_int_bound(3) + 1;
        for _ in 0..trunk_height {
            if !self.feature.place(env, None, r, random, pos) {
                return true;
            }
            pos = offset(pos, Dir::Up);
        }
        let trunk_top = pos;
        let n_branches = random.next_int_bound(3) + 2;
        let mut directions = Dir::HORIZONTAL;
        shuffle(&mut directions, random);
        for branch in &directions[..n_branches as usize] {
            let mut pos = offset(trunk_top, *branch);
            let branch_height = random.next_int_bound(5) + 2;
            let mut segment_length = 0;
            let mut j = 0;
            while j < branch_height && self.feature.place(env, None, r, random, pos) {
                segment_length += 1;
                pos = offset(pos, Dir::Up);
                if j == 0 || segment_length >= 2 && random.next_float() < 0.25f32 {
                    pos = offset(pos, *branch);
                    segment_length = 0;
                }
                j += 1;
            }
        }
        true
    }
}

pub struct CoralClaw {
    feature: Placed,
}

impl CoralClaw {
    pub fn parse(v: &Value, tags: &Tags) -> Option<CoralClaw> {
        Some(CoralClaw {
            feature: parse_placed_ref(&v["feature"], tags)?,
        })
    }

    /// `CoralClawFeature.place`.
    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if !self.feature.place(env, None, r, random, origin) {
            return false;
        }
        let claw = Dir::random_horizontal(random);
        let n_branches = random.next_int_bound(2) + 2;
        let mut possible = [claw, claw.clockwise(), claw.counter_clockwise()];
        shuffle(&mut possible, random);
        for branch in &possible[..n_branches as usize] {
            let branch = *branch;
            let sideway_length = random.next_int_bound(2) + 1;
            let mut pos = offset(origin, branch);
            let (segment, inway_length);
            if branch == claw {
                segment = claw;
                inway_length = random.next_int_bound(3) + 2;
            } else {
                pos = offset(pos, Dir::Up);
                segment = [branch, Dir::Up][random.next_int_bound(2) as usize];
                inway_length = random.next_int_bound(3) + 3;
            }
            let mut i = 0;
            while i < sideway_length && self.feature.place(env, None, r, random, pos) {
                pos = offset(pos, segment);
                i += 1;
            }
            pos = offset(pos, segment.opposite());
            pos = offset(pos, Dir::Up);
            for _ in 0..inway_length {
                pos = offset(pos, claw);
                if !self.feature.place(env, None, r, random, pos) {
                    break;
                }
                if random.next_float() < 0.25f32 {
                    pos = offset(pos, Dir::Up);
                }
            }
        }
        true
    }
}

pub struct SingleBlockPillar {
    block: StateProvider,
    can_replace: Pred,
    direction: Dir,
    chance_to_continue: f32,
    cap: Option<Placed>,
}

impl SingleBlockPillar {
    pub fn parse(v: &Value, tags: &Tags) -> Option<SingleBlockPillar> {
        Some(SingleBlockPillar {
            block: StateProvider::parse(&v["block"], tags)?,
            can_replace: match v.get("can_replace") {
                Some(p) => Pred::parse(p, tags)?,
                None => Pred::True,
            },
            direction: Dir::from_name(v["direction"].as_str()?)?,
            chance_to_continue: v
                .get("chance_to_continue")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
            cap: match v.get("cap_feature") {
                Some(c) => Some(parse_placed_ref(c, tags)?),
                None => None,
            },
        })
    }

    /// `SingleBlockPillarFeature.place`.
    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let mut pos = origin;
        while self.can_replace.test(r, pos)
            && random.next_float() < self.chance_to_continue
            && r.in_world(pos.1)
        {
            let state = self.block.state(r, random, pos);
            r.set(pos.0, pos.1, pos.2, state);
            pos = offset(pos, self.direction);
        }
        pos = offset(pos, self.direction.opposite());
        if let Some(cap) = &self.cap {
            cap.place(env, None, r, random, pos);
        }
        true
    }
}

pub struct ProjectedPatchySquare {
    block: StateProvider,
    project_through: Pred,
    size: IntP,
    max_projection_height: i32,
}

impl ProjectedPatchySquare {
    pub fn parse(v: &Value, tags: &Tags) -> Option<ProjectedPatchySquare> {
        Some(ProjectedPatchySquare {
            block: StateProvider::parse(&v["block"], tags)?,
            project_through: Pred::parse(&v["project_through"], tags)?,
            size: IntP::parse(&v["size"]),
            max_projection_height: v["max_projection_height"].as_i64()? as i32,
        })
    }

    /// `ProjectedRandomPatchySquare.place`.
    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, pos: Pos) -> bool {
        let size = self.size.sample(random);
        let bound = size * size + 1;
        for dx in -size..=size {
            for dz in -size..=size {
                let probability = dx.abs() * dz.abs();
                if random.next_int_bound(bound) < bound - probability {
                    let mut base = (pos.0 + dx, pos.1, pos.2 + dz);
                    let mut drop = self.max_projection_height;
                    while self.project_through.test(r, offset(base, Dir::Down)) {
                        base = offset(base, Dir::Down);
                        drop -= 1;
                        if drop <= 0 {
                            break;
                        }
                    }
                    if let Some(state) = self.block.optional(r, random, base) {
                        r.set(base.0, base.1, base.2, state);
                    }
                }
            }
        }
        true
    }
}

pub struct BlockPile {
    provider: StateProvider,
}

impl BlockPile {
    pub fn parse(v: &Value, tags: &Tags) -> Option<BlockPile> {
        Some(BlockPile {
            provider: StateProvider::parse(&v["state_provider"], tags)?,
        })
    }

    fn try_place(&self, r: &mut Region, random: &mut DecoRandom, p: Pos) {
        if !is_air(r.get(p.0, p.1, p.2)) {
            return;
        }
        let below = r.get(p.0, p.1 - 1, p.2);
        let may = if is(below, "minecraft:dirt_path") {
            random.next_boolean()
        } else {
            face_sturdy(below, Dir::Up)
        };
        if may {
            let state = self.provider.state(r, random, p);
            r.set(p.0, p.1, p.2, state);
        }
    }

    /// `BlockPileFeature.place`.
    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if origin.1 < r.min_y + 5 {
            return false;
        }
        let xr = 2 + random.next_int_bound(2);
        let zr = 2 + random.next_int_bound(2);
        // `BlockPos.betweenClosed`: x fastest, then y, then z.
        for z in origin.2 - zr..=origin.2 + zr {
            for y in origin.1..=origin.1 + 1 {
                for x in origin.0 - xr..=origin.0 + xr {
                    let (xd, zd) = (origin.0 - x, origin.2 - z);
                    if (xd * xd + zd * zd) as f32
                        <= random.next_float() * 10.0f32 - random.next_float() * 6.0f32
                        || (random.next_float() as f64) < 0.031
                    {
                        self.try_place(r, random, (x, y, z));
                    }
                }
            }
        }
        true
    }
}
