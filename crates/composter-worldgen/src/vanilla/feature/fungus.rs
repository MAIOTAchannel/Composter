//! `HugeFungusFeature` (crimson and warped fungi of the nether forests), the world generation
//! variant (`planted = false`).

use serde_json::Value;

use super::bu::*;
use super::{DecoRandom, Pos, Pred, Region, Tags};
use crate::vanilla::random::RandomSource;
use crate::vanilla::settings::block_state;

pub struct HugeFungus {
    valid_base: u16,
    stem: u16,
    hat: u16,
    decor: u16,
    replaceable: Pred,
}

impl HugeFungus {
    pub fn parse(v: &Value, tags: &Tags) -> Option<HugeFungus> {
        if v["planted"].as_bool().unwrap_or(false) {
            return None;
        }
        Some(HugeFungus {
            valid_base: block(block_state(&v["valid_base_block"])),
            stem: block_state(&v["stem_state"]),
            hat: block_state(&v["hat_state"]),
            decor: block_state(&v["decor_state"]),
            replaceable: Pred::parse(&v["replaceable_blocks"], tags)?,
        })
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if block(r.get(origin.0, origin.1 - 1, origin.2)) != self.valid_base {
            return false;
        }
        let mut total_height = next_int(random, 4, 13);
        if random.next_int_bound(12) == 0 {
            total_height *= 2;
        }
        if origin.1 + total_height + 1 >= r.gen_height {
            return false;
        }
        let is_huge = random.next_float() < 0.06f32;
        r.set(origin.0, origin.1, origin.2, st("air"));
        self.place_stem(r, random, origin, total_height, is_huge);
        self.place_hat(r, random, origin, total_height, is_huge);
        true
    }

    fn is_replaceable(&self, r: &Region, p: Pos, check_plants: bool) -> bool {
        if replaceable(r.get(p.0, p.1, p.2)) {
            return true;
        }
        check_plants && self.replaceable.test(r, p)
    }

    fn place_stem(&self, r: &mut Region, random: &mut DecoRandom, o: Pos, total_height: i32, is_huge: bool) {
        let radius = i32::from(is_huge);
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let corner = is_huge && dx.abs() == radius && dz.abs() == radius;
                for dy in 0..total_height {
                    let p = (o.0 + dx, o.1 + dy, o.2 + dz);
                    if self.is_replaceable(r, p, true) {
                        if corner {
                            if random.next_float() < 0.1f32 {
                                r.set(p.0, p.1, p.2, self.stem);
                            }
                        } else {
                            r.set(p.0, p.1, p.2, self.stem);
                        }
                    }
                }
            }
        }
    }

    fn place_hat(&self, r: &mut Region, random: &mut DecoRandom, o: Pos, total_height: i32, is_huge: bool) {
        let place_vines = is(self.hat, "minecraft:nether_wart_block");
        let hat_height = (random.next_int_bound(1 + total_height / 3) + 5).min(total_height);
        let hat_start_y = total_height - hat_height;
        for dy in hat_start_y..=total_height {
            let mut radius = if dy < total_height - random.next_int_bound(3) { 2 } else { 1 };
            if hat_height > 8 && dy < hat_start_y + 4 {
                radius = 3;
            }
            if is_huge {
                radius += 1;
            }
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let edge_x = dx == -radius || dx == radius;
                    let edge_z = dz == -radius || dz == radius;
                    let inside = !edge_x && !edge_z && dy != total_height;
                    let corner = edge_x && edge_z;
                    let hat_bottom = dy < hat_start_y + 3;
                    let p = (o.0 + dx, o.1 + dy, o.2 + dz);
                    if !self.is_replaceable(r, p, false) {
                        continue;
                    }
                    if hat_bottom {
                        if !inside {
                            self.place_hat_drop_block(r, random, p, place_vines);
                        }
                    } else if inside {
                        self.place_hat_block(r, random, p, 0.1, 0.2, if place_vines { 0.1 } else { 0.0 });
                    } else if corner {
                        self.place_hat_block(r, random, p, 0.01, 0.7, if place_vines { 0.083 } else { 0.0 });
                    } else {
                        self.place_hat_block(r, random, p, 5.0E-4, 0.98, if place_vines { 0.07 } else { 0.0 });
                    }
                }
            }
        }
    }

    fn place_hat_block(&self, r: &mut Region, random: &mut DecoRandom, p: Pos, decor_p: f32, hat_p: f32, vines_p: f32) {
        if random.next_float() < decor_p {
            r.set(p.0, p.1, p.2, self.decor);
        } else if random.next_float() < hat_p {
            r.set(p.0, p.1, p.2, self.hat);
            if random.next_float() < vines_p {
                try_place_weeping_vines(r, random, p);
            }
        }
    }

    fn place_hat_drop_block(&self, r: &mut Region, random: &mut DecoRandom, p: Pos, place_vines: bool) {
        if block(r.get(p.0, p.1 - 1, p.2)) == block(self.hat) {
            r.set(p.0, p.1, p.2, self.hat);
        } else if (random.next_float() as f64) < 0.15 {
            r.set(p.0, p.1, p.2, self.hat);
            if place_vines && random.next_int_bound(11) == 0 {
                try_place_weeping_vines(r, random, p);
            }
        }
    }
}

fn next_int(random: &mut DecoRandom, min: i32, max: i32) -> i32 {
    if min >= max { min } else { random.next_int_bound(max - min + 1) + min }
}

fn try_place_weeping_vines(r: &mut Region, random: &mut DecoRandom, hat: Pos) {
    let below = (hat.0, hat.1 - 1, hat.2);
    if !is_air(r.get(below.0, below.1, below.2)) {
        return;
    }
    let mut goal = next_int(random, 1, 5);
    if random.next_int_bound(7) == 0 {
        goal *= 2;
    }
    let mut p = below;
    for height in 0..=goal {
        if is_air(r.get(p.0, p.1, p.2)) {
            if height == goal || !is_air(r.get(p.0, p.1 - 1, p.2)) {
                let age = next_int(random, 23, 25);
                r.set(p.0, p.1, p.2, with_int(st("weeping_vines"), "age", age));
                break;
            }
            r.set(p.0, p.1, p.2, st("weeping_vines_plant"));
        }
        p.1 -= 1;
    }
}
