//! Plant growth on random ticks: cactus, sugar cane, bamboo, kelp and other growing plants, stems,
//! nether wart, cocoa, sweet berries, chorus, budding amethyst, turtle eggs, pitcher and
//! torchflower crops.
use composter_data::blocks::{self, FluidKind};
use composter_data::tags::block_has_tag;
use composter_world::{BlockPos, BlockState, Face};

use super::kinds::{Kind, flag_prop, int_prop, with_int, with_prop};
use super::{Game, offset};
use crate::game::blocks::ContainerFate;
use crate::session::Position;

const HORIZONTAL: [Face; 4] = [Face::North, Face::East, Face::South, Face::West];
/// `Direction.values()`.
const DIRECTIONS: [Face; 6] = [
    Face::Down,
    Face::Up,
    Face::North,
    Face::South,
    Face::West,
    Face::East,
];

pub(super) fn face_name(face: Face) -> &'static str {
    match face {
        Face::Down => "down",
        Face::Up => "up",
        Face::North => "north",
        Face::South => "south",
        Face::West => "west",
        Face::East => "east",
    }
}

fn above(pos: BlockPos) -> BlockPos {
    offset(pos, 0, 1, 0)
}

fn below(pos: BlockPos, n: i32) -> BlockPos {
    offset(pos, 0, -n, 0)
}

/// `(body block, growth direction, growth probability per random tick)` of a growing plant head.
fn head_info(name: &str) -> Option<(&'static str, Face, f64)> {
    Some(match name {
        "minecraft:kelp" => ("minecraft:kelp_plant", Face::Up, 0.14),
        "minecraft:twisting_vines" => ("minecraft:twisting_vines_plant", Face::Up, 0.1),
        "minecraft:weeping_vines" => ("minecraft:weeping_vines_plant", Face::Down, 0.1),
        "minecraft:cave_vines" => ("minecraft:cave_vines_plant", Face::Down, 0.1),
        _ => return None,
    })
}

impl Game {
    pub(super) fn is_empty_block(&self, pos: BlockPos) -> bool {
        self.block_at(pos).is_some_and(BlockState::is_air)
    }

    fn same_block_at(&self, pos: BlockPos, state: BlockState) -> bool {
        let id = blocks::block_id(state);
        id.is_some() && self.block_at(pos).and_then(blocks::block_id) == id
    }

    /// A plant grows to `state` at `pos` (`BlockGrowEvent`, then `setBlock` without updates).
    pub(super) fn grow_block(&mut self, pos: BlockPos, state: BlockState) -> bool {
        if !self.grow_allowed(pos, state) {
            return false;
        }
        self.put_block(pos, state);
        true
    }

    /// [`Game::grow_block`] with neighbour updates (`setBlockAndUpdate`).
    pub(super) fn grow_block_update(&mut self, pos: BlockPos, state: BlockState) -> bool {
        if !self.grow_allowed(pos, state) {
            return false;
        }
        self.apply_block_changes(&[(pos, state)], ContainerFate::Drop);
        true
    }

    fn grow_allowed(&mut self, pos: BlockPos, state: BlockState) -> bool {
        let mut event = crate::extension::Event::BlockGrow {
            pos,
            state,
            cancelled: false,
        };
        self.fire(&mut event);
        !matches!(
            event,
            crate::extension::Event::BlockGrow {
                cancelled: true,
                ..
            }
        )
    }

    /// `CropBlock.getGrowthSpeed`-based bound for stems and the double crops.
    fn growth_roll(&mut self, pos: BlockPos, name: &str) -> bool {
        match self.crop_growth_bound(pos, name) {
            Some(bound) => self.random_ticks.chance_rng.below(bound) == 0,
            None => false,
        }
    }

    pub(super) fn growth_random_tick(&mut self, pos: BlockPos, state: BlockState, kind: Kind) {
        match kind {
            Kind::Other => {}
            Kind::Leaves => self.random_tick_leaves(pos, state),
            Kind::Sapling => self.random_tick_sapling(pos, state),
            Kind::Propagule => self.random_tick_propagule(pos, state),
            Kind::Mushroom => self.random_tick_mushroom(pos, state),
            Kind::Ice => self.random_tick_ice(pos, state),
            Kind::SnowLayer => self.random_tick_snow(pos, state),
            Kind::Spreading => self.random_tick_spreading(pos, state),
            Kind::Nylium => self.random_tick_nylium(pos, state),
            Kind::Cactus => self.random_tick_cactus(pos, state),
            Kind::SugarCane => self.random_tick_sugar_cane(pos, state),
            Kind::BambooStalk => self.random_tick_bamboo(pos, state),
            Kind::BambooSapling => self.random_tick_bamboo_sapling(pos),
            Kind::GrowingHead => self.random_tick_growing_head(pos, state),
            Kind::Stem => self.random_tick_stem(pos, state),
            Kind::NetherWart => {
                let age = int_prop(state, "age").unwrap_or(3);
                if age < 3
                    && self.random_ticks.chance_rng.below(10) == 0
                    && let Some(next) = with_int(state, "age", age + 1)
                {
                    self.grow_block(pos, next);
                }
            }
            Kind::Cocoa => {
                let age = int_prop(state, "age").unwrap_or(2);
                if self.random_ticks.chance_rng.below(5) == 0
                    && age < 2
                    && let Some(next) = with_int(state, "age", age + 1)
                {
                    self.grow_block(pos, next);
                }
            }
            Kind::SweetBerry => {
                let age = int_prop(state, "age").unwrap_or(3);
                if age < 3
                    && self.random_ticks.chance_rng.below(5) == 0
                    && composter_blocks::BlockView::raw_brightness(self, above(pos)) >= 9
                    && let Some(next) = with_int(state, "age", age + 1)
                {
                    self.grow_block(pos, next);
                }
            }
            Kind::ChorusFlower => self.random_tick_chorus_flower(pos, state),
            Kind::Budding => self.random_tick_budding(pos),
            Kind::TurtleEgg => self.random_tick_turtle_egg(pos, state),
            Kind::Pitcher => {
                if self.growth_roll(pos, "minecraft:pitcher_crop") {
                    self.grow_pitcher(pos, state);
                }
            }
            Kind::Torchflower => {
                if self.random_ticks.chance_rng.below(3) != 0 {
                    self.random_tick_torchflower(pos, state);
                }
            }
        }
    }

    fn random_tick_torchflower(&mut self, pos: BlockPos, state: BlockState) {
        let age = int_prop(state, "age").unwrap_or(1);
        if age >= 1 || !self.growth_roll(pos, "minecraft:torchflower_crop") {
            return;
        }
        // `getStateForAge`: the second stage is the mature flower.
        if let Some(next) = blocks::default_state("minecraft:torchflower") {
            self.grow_block(pos, next);
        }
    }

    // ---- cactus and sugar cane ----

    fn random_tick_cactus(&mut self, pos: BlockPos, state: BlockState) {
        let up = above(pos);
        if !self.is_empty_block(up) {
            return;
        }
        let age = int_prop(state, "age").unwrap_or(0);
        let mut height = 1;
        while self.same_block_at(below(pos, height), state) {
            height += 1;
            if height == 3 && age == 15 {
                return;
            }
        }
        let Some(cactus) = blocks::default_state("minecraft:cactus") else {
            return;
        };
        if age == 8 && composter_blocks::can_survive(self, up, cactus) {
            let chance = if height >= 3 { 0.25 } else { 0.1 };
            if self.random_ticks.chance_rng.next_f64() <= chance
                && let Some(flower) = blocks::default_state("minecraft:cactus_flower")
            {
                self.grow_block_update(up, flower);
            }
        } else if age == 15 && height < 3 {
            if self.grow_block_update(up, cactus)
                && let Some(reset) = with_int(state, "age", 0)
            {
                self.put_block(pos, reset);
            }
            return;
        }
        if age < 15
            && let Some(next) = with_int(state, "age", age + 1)
        {
            self.put_block(pos, next);
        }
    }

    fn random_tick_sugar_cane(&mut self, pos: BlockPos, state: BlockState) {
        if !self.is_empty_block(above(pos)) {
            return;
        }
        let mut height = 1;
        while self.same_block_at(below(pos, height), state) {
            height += 1;
        }
        if height >= 3 {
            return;
        }
        let age = int_prop(state, "age").unwrap_or(0);
        if age == 15 {
            if let Some(cane) = blocks::default_state("minecraft:sugar_cane")
                && self.grow_block_update(above(pos), cane)
                && let Some(reset) = with_int(state, "age", 0)
            {
                self.put_block(pos, reset);
            }
        } else if let Some(next) = with_int(state, "age", age + 1) {
            self.put_block(pos, next);
        }
    }

    // ---- bamboo ----

    fn bamboo_height(&self, pos: BlockPos, step: i32) -> i32 {
        let mut height = 0;
        while height < 16
            && self
                .block_at(offset(pos, 0, step * (height + 1), 0))
                .and_then(blocks::name)
                == Some("minecraft:bamboo")
        {
            height += 1;
        }
        height
    }

    pub(super) fn random_tick_bamboo(&mut self, pos: BlockPos, state: BlockState) {
        if int_prop(state, "stage") != Some(0) {
            return;
        }
        if self.random_ticks.chance_rng.below(3) == 0
            && self.is_empty_block(above(pos))
            && composter_blocks::BlockView::raw_brightness(self, above(pos)) >= 9
        {
            let height = self.bamboo_height(pos, -1) + 1;
            if height < 16 {
                self.grow_bamboo(state, pos, height);
            }
        }
    }

    pub(super) fn grow_bamboo(&mut self, state: BlockState, pos: BlockPos, height: i32) {
        let below_pos = below(pos, 1);
        let two_below = below(pos, 2);
        let below_state = self.block_at(below_pos).unwrap_or(BlockState::AIR);
        let two_below_state = self.block_at(two_below).unwrap_or(BlockState::AIR);
        let is_bamboo = |s: BlockState| blocks::name(s) == Some("minecraft:bamboo");
        let leaves_of = |s: BlockState| {
            blocks::properties(s)
                .find(|(k, _)| *k == "leaves")
                .map_or("none", |(_, v)| v)
        };
        let mut leaves = "none";
        let mut changes = Vec::new();
        if height >= 1 {
            if !is_bamboo(below_state) || leaves_of(below_state) == "none" {
                leaves = "small";
            } else {
                leaves = "large";
                if is_bamboo(two_below_state) {
                    changes.extend(with_prop(below_state, "leaves", "small").map(|s| (below_pos, s)));
                    changes.extend(
                        with_prop(two_below_state, "leaves", "none").map(|s| (two_below, s)),
                    );
                }
            }
        }
        let age = if int_prop(state, "age") != Some(1) && !is_bamboo(two_below_state) {
            0
        } else {
            1
        };
        let stage = if (height >= 11 && self.random_ticks.chance_rng.next_f32() < 0.25) || height == 15 {
            1
        } else {
            0
        };
        if let Some(top) = blocks::state_from_properties(
            "minecraft:bamboo",
            &[
                ("age", &age.to_string()),
                ("leaves", leaves),
                ("stage", &stage.to_string()),
            ],
        ) {
            changes.push((above(pos), top));
            if self.grow_allowed(above(pos), top) {
                self.apply_block_changes(&changes, ContainerFate::Drop);
            }
        }
    }

    fn random_tick_bamboo_sapling(&mut self, pos: BlockPos) {
        if self.random_ticks.chance_rng.below(3) == 0
            && self.is_empty_block(above(pos))
            && composter_blocks::BlockView::raw_brightness(self, above(pos)) >= 9
        {
            self.grow_bamboo_sapling(pos);
        }
    }

    pub(super) fn grow_bamboo_sapling(&mut self, pos: BlockPos) {
        if let Some(bamboo) = blocks::state_from_properties(
            "minecraft:bamboo",
            &[("age", "0"), ("leaves", "small"), ("stage", "0")],
        ) && self.grow_block_update(above(pos), bamboo)
        {
            // `BambooSaplingBlock.updateShape`: the sapling turns into the first stalk.
            self.put_block(pos, bamboo);
        }
    }

    // ---- kelp, twisting and weeping vines, cave vines ----

    /// `GrowingPlantHeadBlock.canGrowInto`: kelp grows into water, the vines into air.
    pub(super) fn head_can_grow_into(&self, head: BlockState, pos: BlockPos) -> bool {
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        if blocks::name(head) == Some("minecraft:kelp") {
            blocks::name(state) == Some("minecraft:water")
        } else {
            state.is_air()
        }
    }

    /// The head `head` as the body block below the new head.
    fn head_to_body(&self, head: BlockState, body: &str) -> Option<BlockState> {
        let mut body = blocks::default_state(body)?;
        if flag_prop(head, "berries")
            && let Some(with_berries) = with_prop(body, "berries", "true")
        {
            body = with_berries;
        }
        Some(body)
    }

    fn random_tick_growing_head(&mut self, pos: BlockPos, state: BlockState) {
        let Some((body, direction, probability)) = blocks::name(state).and_then(head_info) else {
            return;
        };
        let age = int_prop(state, "age").unwrap_or(25);
        if age >= 25 || self.random_ticks.chance_rng.next_f64() >= probability {
            return;
        }
        let growth = direction.offset(pos);
        if !self.head_can_grow_into(state, growth) {
            return;
        }
        let mut next = with_int(state, "age", age + 1).unwrap_or(state);
        if blocks::name(state) == Some("minecraft:cave_vines") {
            let berries = self.random_ticks.chance_rng.next_f32() < 0.11;
            next = with_prop(next, "berries", if berries { "true" } else { "false" }).unwrap_or(next);
        }
        self.grow_head(pos, state, body, growth, next);
    }

    fn grow_head(&mut self, pos: BlockPos, old: BlockState, body: &str, growth: BlockPos, new: BlockState) {
        if !self.grow_allowed(growth, new) {
            return;
        }
        let mut changes = Vec::new();
        changes.extend(self.head_to_body(old, body).map(|b| (pos, b)));
        changes.push((growth, new));
        self.apply_block_changes(&changes, ContainerFate::Drop);
    }

    /// `GrowingPlantHeadBlock.performBonemeal` for the head at `pos`.
    pub(super) fn bonemeal_growing_head(&mut self, pos: BlockPos, state: BlockState) {
        let Some((body, direction, _)) = blocks::name(state).and_then(head_info) else {
            return;
        };
        let name = blocks::name(state).unwrap_or("");
        let count = if name == "minecraft:kelp" || name == "minecraft:cave_vines" {
            1
        } else {
            // `NetherVines.getBlocksToGrowWhenBonemealed`
            let mut probability = 1.0;
            let mut n = 0;
            while self.rng.next_f64() < probability {
                probability *= 0.826;
                n += 1;
            }
            n
        };
        let mut head_pos = pos;
        let mut head = state;
        let mut age = (int_prop(state, "age").unwrap_or(0) + 1).min(25);
        for _ in 0..count {
            let growth = direction.offset(head_pos);
            if !self.head_can_grow_into(state, growth) {
                break;
            }
            let mut next = with_int(state, "age", age).unwrap_or(state);
            if name == "minecraft:cave_vines" {
                let berries = self.rng.next_f32() < 0.11;
                next = with_prop(next, "berries", if berries { "true" } else { "false" }).unwrap_or(next);
            }
            self.grow_head(head_pos, head, body, growth, next);
            head_pos = growth;
            head = next;
            age = (age + 1).min(25);
        }
    }

    // ---- stems and crops ----

    fn random_tick_stem(&mut self, pos: BlockPos, state: BlockState) {
        if composter_blocks::BlockView::raw_brightness(self, pos) < 9 {
            return;
        }
        let name = blocks::name(state).unwrap_or("");
        if !self.growth_roll(pos, name) {
            return;
        }
        let age = int_prop(state, "age").unwrap_or(7);
        if age < 7 {
            if let Some(next) = with_int(state, "age", age + 1) {
                self.grow_block(pos, next);
            }
            return;
        }
        let (fruit, attached) = if name == "minecraft:melon_stem" {
            ("minecraft:melon", "minecraft:attached_melon_stem")
        } else {
            ("minecraft:pumpkin", "minecraft:attached_pumpkin_stem")
        };
        let direction = HORIZONTAL[self.random_ticks.chance_rng.below(4) as usize];
        let target = direction.offset(pos);
        let ground = self.block_at(below(target, 1));
        if self.is_empty_block(target)
            && ground.is_some_and(|g| block_has_tag(g, "supports_stem_fruit"))
            && let (Some(fruit), Some(stem)) = (
                blocks::default_state(fruit),
                blocks::state_from_properties(attached, &[("facing", face_name(direction))]),
            )
            && self.grow_allowed(target, fruit)
        {
            self.apply_block_changes(&[(target, fruit), (pos, stem)], ContainerFate::Drop);
        }
    }

    /// `PitcherCropBlock.grow`: one more age step; from age 3 the plant is two blocks tall.
    pub(super) fn grow_pitcher(&mut self, pos: BlockPos, state: BlockState) {
        let lower = if blocks::properties(state).any(|p| p == ("half", "upper")) {
            below(pos, 1)
        } else {
            pos
        };
        let Some(lower_state) = self.block_at(lower) else {
            return;
        };
        let current = int_prop(lower_state, "age").unwrap_or(4);
        let age = (current + 1).min(4);
        let double = age >= 3;
        let room = |g: &Game| {
            g.block_at(above(lower)).is_some_and(|s| {
                s.is_air() || blocks::name(s) == Some("minecraft:pitcher_crop")
            })
        };
        if current >= 4
            || composter_blocks::BlockView::raw_brightness(self, lower) < 8
            || (double && !room(self))
        {
            return;
        }
        let Some(next_lower) = with_int(lower_state, "age", age) else {
            return;
        };
        if !self.grow_allowed(lower, next_lower) {
            return;
        }
        let mut changes = vec![(lower, next_lower)];
        if double && let Some(upper) = with_prop(next_lower, "half", "upper") {
            changes.push((above(lower), upper));
        }
        self.apply_block_changes(&changes, ContainerFate::Drop);
    }
    // ---- chorus flower ----

    fn chorus_all_neighbours_empty(&self, pos: BlockPos, ignore: Option<Face>) -> bool {
        HORIZONTAL
            .iter()
            .all(|&f| Some(f) == ignore || self.is_empty_block(f.offset(pos)))
    }

    fn random_tick_chorus_flower(&mut self, pos: BlockPos, state: BlockState) {
        let up = above(pos);
        let age = int_prop(state, "age").unwrap_or(5);
        let max_y = self.chunks.y_range.1 - 1;
        if !self.is_empty_block(up) || up.y > max_y || age >= 5 {
            return;
        }
        let Some(plant) = blocks::default_state("minecraft:chorus_plant") else {
            return;
        };
        let below_state = self.block_at(below(pos, 1)).unwrap_or(BlockState::AIR);
        let supports = |s: BlockState| block_has_tag(s, "supports_chorus_flower");
        let mut grow_up = false;
        let mut pillar_on_support = false;
        if supports(below_state) {
            grow_up = true;
        } else if blocks::name(below_state) == Some("minecraft:chorus_plant") {
            let mut height = 1;
            for _ in 0..4 {
                let test = self.block_at(below(pos, height + 1)).unwrap_or(BlockState::AIR);
                if blocks::name(test) != Some("minecraft:chorus_plant") {
                    if supports(test) {
                        pillar_on_support = true;
                    }
                    break;
                }
                height += 1;
            }
            let bound = if pillar_on_support { 5 } else { 4 };
            if height < 2 || height <= self.random_ticks.chance_rng.below(bound) as i32 {
                grow_up = true;
            }
        } else if below_state.is_air() {
            grow_up = true;
        }
        let flower = |age: i32| with_int(state, "age", age).unwrap_or(state);
        if grow_up && self.chorus_all_neighbours_empty(up, None) && self.is_empty_block(offset(pos, 0, 2, 0)) {
            if self.grow_allowed(up, flower(age)) {
                self.apply_block_changes(&[(pos, plant), (up, flower(age))], ContainerFate::Drop);
                self.send_level_event(1033, up, 0);
            }
        } else if age < 4 {
            let mut attempts = self.random_ticks.chance_rng.below(4);
            if pillar_on_support {
                attempts += 1;
            }
            let mut changes = Vec::new();
            for _ in 0..attempts {
                let direction = HORIZONTAL[self.random_ticks.chance_rng.below(4) as usize];
                let target = direction.offset(pos);
                let opposite = match direction {
                    Face::North => Face::South,
                    Face::South => Face::North,
                    Face::East => Face::West,
                    _ => Face::East,
                };
                if self.is_empty_block(target)
                    && self.is_empty_block(below(target, 1))
                    && self.chorus_all_neighbours_empty(target, Some(opposite))
                    && !changes.iter().any(|(p, _)| *p == target)
                {
                    changes.push((target, flower(age + 1)));
                    self.send_level_event(1033, target, 0);
                }
            }
            if changes.is_empty() {
                self.kill_chorus_flower(pos, state);
            } else {
                changes.insert(0, (pos, plant));
                self.apply_block_changes(&changes, ContainerFate::Drop);
            }
        } else {
            self.kill_chorus_flower(pos, state);
        }
    }

    fn kill_chorus_flower(&mut self, pos: BlockPos, state: BlockState) {
        if let Some(dead) = with_int(state, "age", 5) {
            self.put_block(pos, dead);
            self.send_level_event(1034, pos, 0);
        }
    }

    // ---- budding amethyst ----

    fn random_tick_budding(&mut self, pos: BlockPos) {
        if self.random_ticks.chance_rng.below(5) != 0 {
            return;
        }
        let direction = DIRECTIONS[self.random_ticks.chance_rng.below(6) as usize];
        let target = direction.offset(pos);
        let Some(rel) = self.block_at(target) else {
            return;
        };
        let water = blocks::fluid(rel).is_some_and(|f| f.kind == FluidKind::Water && f.is_source);
        let facing_matches = |s: BlockState| {
            blocks::properties(s).any(|p| p == ("facing", face_name(direction)))
        };
        let next = if rel.is_air() || (blocks::name(rel) == Some("minecraft:water") && water) {
            Some("minecraft:small_amethyst_bud")
        } else {
            match blocks::name(rel) {
                Some("minecraft:small_amethyst_bud") if facing_matches(rel) => {
                    Some("minecraft:medium_amethyst_bud")
                }
                Some("minecraft:medium_amethyst_bud") if facing_matches(rel) => {
                    Some("minecraft:large_amethyst_bud")
                }
                Some("minecraft:large_amethyst_bud") if facing_matches(rel) => {
                    Some("minecraft:amethyst_cluster")
                }
                _ => None,
            }
        };
        if let Some(name) = next
            && let Some(state) = blocks::state_from_properties(
                name,
                &[
                    ("facing", face_name(direction)),
                    ("waterlogged", if water { "true" } else { "false" }),
                ],
            )
        {
            self.grow_block_update(target, state);
        }
    }

    // ---- turtle eggs ----

    fn random_tick_turtle_egg(&mut self, pos: BlockPos, state: BlockState) {
        // `TURTLE_EGG_HATCH_CHANCE`: certain at dawn (ticks 21062..21905 of the day), else 0.002.
        let time = self.world.time_of_day % 24_000;
        let chance = if (21_062..21_905).contains(&time) { 1.0 } else { 0.002 };
        if self.random_ticks.chance_rng.next_f32() >= chance {
            return;
        }
        let on_sand = self
            .block_at(below(pos, 1))
            .is_some_and(|s| block_has_tag(s, "sand"));
        if !on_sand {
            return;
        }
        let at = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 0.5,
            z: f64::from(pos.z) + 0.5,
        };
        let pitch = 0.9 + self.random_ticks.chance_rng.next_f32() * 0.2;
        let hatch = int_prop(state, "hatch").unwrap_or(0);
        if hatch < 2 {
            self.world_sound("block.turtle_egg.crack", at, 0.7, pitch);
            if let Some(next) = with_int(state, "hatch", hatch + 1) {
                self.put_block(pos, next);
            }
            return;
        }
        self.world_sound("block.turtle_egg.hatch", at, 0.7, pitch);
        self.apply_block_changes(&[(pos, BlockState::AIR)], ContainerFate::Drop);
        let eggs = int_prop(state, "eggs").unwrap_or(1);
        for i in 0..eggs {
            self.send_level_event(2001, pos, state.0 as i32);
            if let Some(kind) = composter_data::entities::id("minecraft:turtle") {
                let spot = Position {
                    x: f64::from(pos.x) + 0.3 + f64::from(i) * 0.2,
                    y: f64::from(pos.y),
                    z: f64::from(pos.z) + 0.3,
                };
                if let Some(baby) = self.spawn_baby_mob(kind, spot) {
                    self.hatched_turtle(baby, pos);
                }
            }
        }
    }
}
