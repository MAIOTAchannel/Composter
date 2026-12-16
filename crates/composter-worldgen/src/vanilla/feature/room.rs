//! `MonsterRoomFeature` (dungeons).

use std::collections::HashSet;
use std::sync::Arc;

use composter_nbt::{Compound, Tag};

use super::bu::*;
use super::{DecoRandom, Pos, Region, Tags};
use crate::vanilla::random::RandomSource;

pub struct MonsterRoom {
    cannot_replace: Arc<HashSet<u16>>,
}

fn solid_render(s: u16) -> bool {
    composter_data::blocks::is_solid_render(composter_world::BlockState(s as u32))
}

/// `StructurePiece.reorient` for a chest.
fn reorient_chest(r: &Region, p: Pos, state: u16) -> u16 {
    let mut solid_neighbor: Option<Dir> = None;
    for d in Dir::HORIZONTAL {
        let q = offset(p, d);
        let s = r.get(q.0, q.1, q.2);
        if is(s, "minecraft:chest") {
            return state;
        }
        if solid_render(s) {
            if solid_neighbor.is_some() {
                solid_neighbor = None;
                break;
            }
            solid_neighbor = Some(d);
        }
    }
    if let Some(d) = solid_neighbor {
        return with(state, "facing", d.opposite().name());
    }
    let mut lock = Dir::from_name(prop(state, "facing").unwrap_or("north")).unwrap_or(Dir::North);
    let at = |d: Dir| {
        let q = offset(p, d);
        solid_render(r.get(q.0, q.1, q.2))
    };
    if at(lock) {
        lock = lock.opposite();
    }
    if at(lock) {
        lock = lock.clockwise();
    }
    if at(lock) {
        lock = lock.opposite();
    }
    with(state, "facing", lock.name())
}

impl MonsterRoom {
    pub fn parse(tags: &Tags) -> MonsterRoom {
        MonsterRoom {
            cannot_replace: tags.tag("minecraft:features_cannot_replace"),
        }
    }

    fn safe_set(&self, r: &mut Region, p: Pos, s: u16) {
        if !self.cannot_replace.contains(&block(r.get(p.0, p.1, p.2))) {
            r.set(p.0, p.1, p.2, s);
        }
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let xr = random.next_int_bound(2) + 2;
        let (min_x, max_x) = (-xr - 1, xr + 1);
        let zr = random.next_int_bound(2) + 2;
        let (min_z, max_z) = (-zr - 1, zr + 1);
        let mut holes = 0;
        for dx in min_x..=max_x {
            for dy in -1..=4 {
                for dz in min_z..=max_z {
                    let p = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    let solid_here = solid(r.get(p.0, p.1, p.2));
                    if dy == -1 && !solid_here {
                        return false;
                    }
                    if dy == 4 && !solid_here {
                        return false;
                    }
                    if (dx == min_x || dx == max_x || dz == min_z || dz == max_z)
                        && dy == 0
                        && is_air(r.get(p.0, p.1, p.2))
                        && is_air(r.get(p.0, p.1 + 1, p.2))
                    {
                        holes += 1;
                    }
                }
            }
        }
        if !(1..=5).contains(&holes) {
            return false;
        }
        let cave_air = st("cave_air");
        let (cobble, mossy) = (st("cobblestone"), st("mossy_cobblestone"));
        for dx in min_x..=max_x {
            for dy in (-1..=3).rev() {
                for dz in min_z..=max_z {
                    let wall = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    let ws = r.get(wall.0, wall.1, wall.2);
                    if dx == min_x
                        || dy == -1
                        || dz == min_z
                        || dx == max_x
                        || dy == 4
                        || dz == max_z
                    {
                        let below = r.get(wall.0, wall.1 - 1, wall.2);
                        if wall.1 >= r.min_y && !solid(below) {
                            r.set(wall.0, wall.1, wall.2, cave_air);
                        } else if solid(ws) && !is(ws, "minecraft:chest") {
                            if dy == -1 && random.next_int_bound(4) != 0 {
                                self.safe_set(r, wall, mossy);
                            } else {
                                self.safe_set(r, wall, cobble);
                            }
                        }
                    } else if !is(ws, "minecraft:chest") && !is(ws, "minecraft:spawner") {
                        self.safe_set(r, wall, cave_air);
                    }
                }
            }
        }
        for _ in 0..2 {
            for _ in 0..3 {
                let xc = origin.0 + random.next_int_bound(xr * 2 + 1) - xr;
                let yc = origin.1;
                let zc = origin.2 + random.next_int_bound(zr * 2 + 1) - zr;
                let chest = (xc, yc, zc);
                if is_air(r.get(xc, yc, zc)) {
                    let mut walls = 0;
                    for d in Dir::HORIZONTAL {
                        let q = offset(chest, d);
                        if solid(r.get(q.0, q.1, q.2)) {
                            walls += 1;
                        }
                    }
                    if walls == 1 {
                        let state = reorient_chest(r, chest, st("chest"));
                        self.safe_set(r, chest, state);
                        let seed = random.next_long();
                        let mut c = Compound::new();
                        c.insert("id", Tag::string("minecraft:chest"));
                        c.insert("x", chest.0);
                        c.insert("y", chest.1);
                        c.insert("z", chest.2);
                        c.insert("LootTable", Tag::string("minecraft:chests/simple_dungeon"));
                        c.insert("LootTableSeed", seed);
                        r.block_entities.insert(chest, c);
                        break;
                    }
                }
            }
        }
        self.safe_set(r, origin, st("spawner"));
        let mob = [
            "minecraft:skeleton",
            "minecraft:zombie",
            "minecraft:zombie",
            "minecraft:spider",
        ][random.next_int_bound(4) as usize];
        let mut entity = Compound::new();
        entity.insert("id", Tag::string(mob));
        let mut spawn = Compound::new();
        spawn.insert("entity", entity);
        let mut c = Compound::new();
        c.insert("id", Tag::string("minecraft:mob_spawner"));
        c.insert("x", origin.0);
        c.insert("y", origin.1);
        c.insert("z", origin.2);
        c.insert("SpawnData", spawn);
        r.block_entities.insert(origin, c);
        true
    }
}
