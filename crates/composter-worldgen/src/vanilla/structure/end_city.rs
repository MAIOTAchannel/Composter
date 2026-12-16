//! End city pieces (`EndCityPieces` / `EndCityStructure.generatePieces`).
//!
//! Every piece is an `EndCityPiece` template piece (`end_city/<name>`, pivot zero, no mirror,
//! ignoring structure blocks and, unless `overwrite`, air). Its post processing lives in
//! `pieces.rs` (`TKind::EndCity`).

use super::bbox::BoundingBox;
use super::placement::StructureDef;
use super::start::{Piece, PieceData, TKind, TemplatePiece};
use super::template::{self, Mirror, Pos, Rotation};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{RandomSource, WorldgenRandom};

const MAX_GEN_DEPTH: i32 = 8;

const TOWER_BRIDGES: [(Rotation, Pos); 4] = [
    (Rotation::None, (1, -1, 0)),
    (Rotation::Cw90, (6, -1, 1)),
    (Rotation::Ccw90, (0, -1, 5)),
    (Rotation::Cw180, (5, -1, 6)),
];

const FAT_TOWER_BRIDGES: [(Rotation, Pos); 4] = [
    (Rotation::None, (4, -1, 0)),
    (Rotation::Cw90, (12, -1, 4)),
    (Rotation::Ccw90, (0, -1, 8)),
    (Rotation::Cw180, (8, -1, 12)),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Generator {
    HouseTower,
    Tower,
    TowerBridge,
    FatTower,
}

/// A piece while the layout is built.
#[derive(Clone)]
struct EcPiece {
    name: &'static str,
    pos: Pos,
    rot: Rotation,
    overwrite: bool,
    bb: BoundingBox,
    depth: i32,
}

struct Builder {
    /// `TOWER_BRIDGE_GENERATOR.shipCreated`.
    ship_created: bool,
    failed: bool,
}

fn rotated(a: Rotation, b: Rotation) -> Rotation {
    Rotation::ALL[((a.steps() + b.steps()) & 3) as usize]
}

pub(super) const PREFIX: &str = "minecraft:end_city/";

fn template_name(name: &str) -> String {
    format!("{PREFIX}{name}")
}

impl Builder {
    fn new_piece(
        &mut self,
        name: &'static str,
        pos: Pos,
        rot: Rotation,
        overwrite: bool,
    ) -> EcPiece {
        let bb = match template::template(&template_name(name)) {
            Some(tpl) => tpl.bounding_box(pos, rot, (0, 0, 0), Mirror::None),
            None => {
                self.failed = true;
                BoundingBox::from_corners(pos, pos)
            }
        };
        EcPiece {
            name,
            pos,
            rot,
            overwrite,
            bb,
            depth: 0,
        }
    }

    /// `addPiece`: the child placed at the parent's template position plus the offset in the
    /// parent's rotation (both pivots are zero).
    fn add_piece(
        &mut self,
        parent: &EcPiece,
        offset: Pos,
        name: &'static str,
        rot: Rotation,
        overwrite: bool,
    ) -> EcPiece {
        let o = template::transform(offset, Mirror::None, parent.rot, (0, 0, 0));
        self.new_piece(
            name,
            (parent.pos.0 + o.0, parent.pos.1 + o.1, parent.pos.2 + o.2),
            rot,
            overwrite,
        )
    }

    /// `addHelper`: appends and returns the index of the piece.
    fn add(pieces: &mut Vec<EcPiece>, p: EcPiece) -> usize {
        pieces.push(p);
        pieces.len() - 1
    }

    fn recursive_children(
        &mut self,
        generator: Generator,
        gen_depth: i32,
        parent: &EcPiece,
        offset: Pos,
        pieces: &mut Vec<EcPiece>,
        random: &mut dyn RandomSource,
    ) -> bool {
        if gen_depth > MAX_GEN_DEPTH {
            return false;
        }
        let mut children = Vec::new();
        if self.generate(generator, gen_depth, parent, offset, &mut children, random) {
            let mut collision = false;
            let tag = random.next_int();
            for child in children.iter_mut() {
                child.depth = tag;
                if let Some(c) = pieces.iter().find(|p| p.bb.intersects(&child.bb))
                    && c.depth != parent.depth
                {
                    collision = true;
                    break;
                }
            }
            if !collision {
                pieces.append(&mut children);
                return true;
            }
        }
        false
    }

    fn generate(
        &mut self,
        generator: Generator,
        gen_depth: i32,
        parent: &EcPiece,
        offset: Pos,
        pieces: &mut Vec<EcPiece>,
        random: &mut dyn RandomSource,
    ) -> bool {
        match generator {
            Generator::HouseTower => self.house_tower(gen_depth, parent, offset, pieces, random),
            Generator::Tower => self.tower(gen_depth, parent, pieces, random),
            Generator::TowerBridge => self.tower_bridge(gen_depth, parent, pieces, random),
            Generator::FatTower => self.fat_tower(gen_depth, parent, pieces, random),
        }
    }

    fn house_tower(
        &mut self,
        gen_depth: i32,
        parent: &EcPiece,
        offset: Pos,
        pieces: &mut Vec<EcPiece>,
        random: &mut dyn RandomSource,
    ) -> bool {
        if gen_depth > MAX_GEN_DEPTH {
            return false;
        }
        let rot = parent.rot;
        let p = self.add_piece(parent, offset, "base_floor", rot, true);
        let mut last = Self::add(pieces, p);
        let floors = random.next_int_bound(3);
        if floors == 0 {
            let p = self.add_piece(&pieces[last], (-1, 4, -1), "base_roof", rot, true);
            Self::add(pieces, p);
        } else if floors == 1 {
            let p = self.add_piece(&pieces[last], (-1, 0, -1), "second_floor_2", rot, false);
            last = Self::add(pieces, p);
            let p = self.add_piece(&pieces[last], (-1, 8, -1), "second_roof", rot, false);
            last = Self::add(pieces, p);
            let parent = pieces[last].clone();
            self.recursive_children(
                Generator::Tower,
                gen_depth + 1,
                &parent,
                (0, 0, 0),
                pieces,
                random,
            );
        } else if floors == 2 {
            let p = self.add_piece(&pieces[last], (-1, 0, -1), "second_floor_2", rot, false);
            last = Self::add(pieces, p);
            let p = self.add_piece(&pieces[last], (-1, 4, -1), "third_floor_2", rot, false);
            last = Self::add(pieces, p);
            let p = self.add_piece(&pieces[last], (-1, 8, -1), "third_roof", rot, true);
            last = Self::add(pieces, p);
            let parent = pieces[last].clone();
            self.recursive_children(
                Generator::Tower,
                gen_depth + 1,
                &parent,
                (0, 0, 0),
                pieces,
                random,
            );
        }
        true
    }

    fn tower(
        &mut self,
        gen_depth: i32,
        parent: &EcPiece,
        pieces: &mut Vec<EcPiece>,
        random: &mut dyn RandomSource,
    ) -> bool {
        let rot = parent.rot;
        let ox = 3 + random.next_int_bound(2);
        let oz = 3 + random.next_int_bound(2);
        let p = self.add_piece(parent, (ox, -3, oz), "tower_base", rot, true);
        let mut last = Self::add(pieces, p);
        let p = self.add_piece(&pieces[last], (0, 7, 0), "tower_piece", rot, true);
        last = Self::add(pieces, p);
        let mut bridge = if random.next_int_bound(3) == 0 {
            Some(last)
        } else {
            None
        };
        let height = 1 + random.next_int_bound(3);
        for i in 0..height {
            let p = self.add_piece(&pieces[last], (0, 4, 0), "tower_piece", rot, true);
            last = Self::add(pieces, p);
            if i < height - 1 && random.next_boolean() {
                bridge = Some(last);
            }
        }
        if let Some(b) = bridge {
            let bridge_piece = pieces[b].clone();
            for (r, off) in TOWER_BRIDGES {
                if random.next_boolean() {
                    let p = self.add_piece(&bridge_piece, off, "bridge_end", rotated(rot, r), true);
                    let start = Self::add(pieces, p);
                    let start = pieces[start].clone();
                    self.recursive_children(
                        Generator::TowerBridge,
                        gen_depth + 1,
                        &start,
                        (0, 0, 0),
                        pieces,
                        random,
                    );
                }
            }
            let p = self.add_piece(&pieces[last], (-1, 4, -1), "tower_top", rot, true);
            Self::add(pieces, p);
        } else {
            if gen_depth != 7 {
                let parent = pieces[last].clone();
                return self.recursive_children(
                    Generator::FatTower,
                    gen_depth + 1,
                    &parent,
                    (0, 0, 0),
                    pieces,
                    random,
                );
            }
            let p = self.add_piece(&pieces[last], (-1, 4, -1), "tower_top", rot, true);
            Self::add(pieces, p);
        }
        true
    }

    fn tower_bridge(
        &mut self,
        gen_depth: i32,
        parent: &EcPiece,
        pieces: &mut Vec<EcPiece>,
        random: &mut dyn RandomSource,
    ) -> bool {
        let rot = parent.rot;
        let length = random.next_int_bound(4) + 1;
        let p = self.add_piece(parent, (0, 0, -4), "bridge_piece", rot, true);
        let mut last = Self::add(pieces, p);
        pieces[last].depth = -1;
        let mut next_y = 0;
        for _ in 0..length {
            if random.next_boolean() {
                let p = self.add_piece(&pieces[last], (0, next_y, -4), "bridge_piece", rot, true);
                last = Self::add(pieces, p);
                next_y = 0;
            } else {
                let p = if random.next_boolean() {
                    self.add_piece(
                        &pieces[last],
                        (0, next_y, -4),
                        "bridge_steep_stairs",
                        rot,
                        true,
                    )
                } else {
                    self.add_piece(
                        &pieces[last],
                        (0, next_y, -8),
                        "bridge_gentle_stairs",
                        rot,
                        true,
                    )
                };
                last = Self::add(pieces, p);
                next_y = 4;
            }
        }
        if !self.ship_created && random.next_int_bound(10 - gen_depth) == 0 {
            let ox = -8 + random.next_int_bound(8);
            let oz = -70 + random.next_int_bound(10);
            let p = self.add_piece(&pieces[last], (ox, next_y, oz), "ship", rot, true);
            Self::add(pieces, p);
            self.ship_created = true;
        } else {
            let parent = pieces[last].clone();
            if !self.recursive_children(
                Generator::HouseTower,
                gen_depth + 1,
                &parent,
                (-3, next_y + 1, -11),
                pieces,
                random,
            ) {
                return false;
            }
        }
        let p = self.add_piece(
            &pieces[last],
            (4, next_y, 0),
            "bridge_end",
            rotated(rot, Rotation::Cw180),
            true,
        );
        last = Self::add(pieces, p);
        pieces[last].depth = -1;
        true
    }

    fn fat_tower(
        &mut self,
        gen_depth: i32,
        parent: &EcPiece,
        pieces: &mut Vec<EcPiece>,
        random: &mut dyn RandomSource,
    ) -> bool {
        let rot = parent.rot;
        let p = self.add_piece(parent, (-3, 4, -3), "fat_tower_base", rot, true);
        let mut last = Self::add(pieces, p);
        let p = self.add_piece(&pieces[last], (0, 4, 0), "fat_tower_middle", rot, true);
        last = Self::add(pieces, p);
        let mut i = 0;
        while i < 2 && random.next_int_bound(3) != 0 {
            let p = self.add_piece(&pieces[last], (0, 8, 0), "fat_tower_middle", rot, true);
            last = Self::add(pieces, p);
            let middle = pieces[last].clone();
            for (r, off) in FAT_TOWER_BRIDGES {
                if random.next_boolean() {
                    let p = self.add_piece(&middle, off, "bridge_end", rotated(rot, r), true);
                    let start = Self::add(pieces, p);
                    let start = pieces[start].clone();
                    self.recursive_children(
                        Generator::TowerBridge,
                        gen_depth + 1,
                        &start,
                        (0, 0, 0),
                        pieces,
                        random,
                    );
                }
            }
            i += 1;
        }
        let p = self.add_piece(&pieces[last], (-2, 8, -2), "fat_tower_top", rot, true);
        Self::add(pieces, p);
        true
    }
}

/// `EndCityPieces.startHouseTower` from the generation stub.
#[allow(unused_variables)]
pub fn pieces(
    g: &VanillaGenerator,
    def: &StructureDef,
    stub: Pos,
    rot: Rotation,
    cx: i32,
    cz: i32,
    random: &mut WorldgenRandom,
) -> Option<Vec<Piece>> {
    let mut b = Builder {
        ship_created: false,
        failed: false,
    };
    let mut list: Vec<EcPiece> = Vec::new();
    let p = b.new_piece("base_floor", stub, rot, true);
    let mut last = Builder::add(&mut list, p);
    let p = b.add_piece(&list[last], (-1, 0, -1), "second_floor_1", rot, false);
    last = Builder::add(&mut list, p);
    let p = b.add_piece(&list[last], (-1, 4, -1), "third_floor_1", rot, false);
    last = Builder::add(&mut list, p);
    let p = b.add_piece(&list[last], (-1, 8, -1), "third_roof", rot, true);
    last = Builder::add(&mut list, p);
    let parent = list[last].clone();
    b.recursive_children(Generator::Tower, 1, &parent, (0, 0, 0), &mut list, random);
    if b.failed {
        return None;
    }
    Some(
        list.into_iter()
            .map(|p| Piece {
                ty: "minecraft:ecp",
                bb: p.bb,
                depth: p.depth,
                data: PieceData::Template(TemplatePiece {
                    kind: TKind::EndCity {
                        overwrite: p.overwrite,
                    },
                    template: template_name(p.name),
                    pos: p.pos,
                    rot: p.rot,
                    mirror: Mirror::None,
                    pivot: (0, 0, 0),
                }),
            })
            .collect(),
    )
}
