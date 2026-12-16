//! Shearing (`Shearable`) and the sheep's grazing.
//!
//! * A sheep that is not a lamb and not sheared drops its wool (`shearing/sheep/<colour>`) and is
//!   `Sheared` (saved with `Color`). A sheared sheep refuses the shears without using them.
//! * A mooshroom that is not a lamb turns into a cow and drops its five mushrooms
//!   (`shearing/mooshroom/<Type>`); a snow golem with its `Pumpkin` drops a carved pumpkin; a
//!   bogged that is not `sheared` drops mushrooms (`shearing/bogged`).
//! * A player uses one durability point and plays `GameEvent.SHEAR` (a sculk sensor hears it); a
//!   dispenser facing the animal shears the first ready one in the cell in front of it.
//! * `EatBlockGoal`: a sheep whose feet are in short grass, or that stands on a grass block,
//!   eats it with a chance of 1 in 1000 per tick (1 in 50 for a lamb). The animation takes 40
//!   ticks, the grass is gone (short grass broken, a grass block turned into dirt, unless
//!   `mob_griefing` is off) after 36 of them and the wool grows back (a lamb also ages 60 s).
//!
//! The wool colour of a lamb is not inherited from its parents (`Sheep.getOffspringColor`).

use composter_data::{blocks, items};
use composter_nbt::Tag;
use composter_world::{BlockPos, BlockState};

use super::super::Game;
use super::super::blocks::ContainerFate;
use super::super::combat::within_box_range;
use super::super::mining::eye_height;
use super::super::phys::Bx;
use crate::session::{EntityStatus, GameMode, Hand, ItemStack, Position, SpeciesPose, ViewUpdate};

const SHEEP: &str = "minecraft:sheep";
const MOOSHROOM: &str = "minecraft:mooshroom";
const SNOW_GOLEM: &str = "minecraft:snow_golem";
const BOGGED: &str = "minecraft:bogged";
const SHEARS: &str = "minecraft:shears";
/// The grass goes when the animation counter is down to 4.
const EAT_EFFECT_AT: u64 = 36;
/// The entity event that starts the grazing animation (`EntityEvent.EAT_GRASS`).
const EAT_GRASS_EVENT: u8 = 10;

const DYES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// The DyeColor id of a dye item (`minecraft:red_dye` is 14).
pub(in crate::game) fn dye_item_color(item: &str) -> Option<u8> {
    let name = item.strip_prefix("minecraft:")?.strip_suffix("_dye")?;
    DYES.iter().position(|d| *d == name).map(|p| p as u8)
}

/// Whether a species can be sheared.
pub(in crate::game) fn shearable(name: &str) -> bool {
    matches!(name, SHEEP | MOOSHROOM | SNOW_GOLEM | BOGGED)
}

impl super::Mob {
    /// The `DyeColor` id of a sheep (`Color`).
    pub(in crate::game) fn sheep_color(&self) -> u8 {
        match self.common.extra.get("Color") {
            Some(Tag::Byte(c)) => (*c as u8).min(15),
            _ => 0,
        }
    }

    pub(in crate::game) fn is_sheared(&self) -> bool {
        match self.name {
            SHEEP => matches!(self.common.extra.get("Sheared"), Some(Tag::Byte(v)) if *v != 0),
            BOGGED => matches!(self.common.extra.get("sheared"), Some(Tag::Byte(v)) if *v != 0),
            _ => false,
        }
    }

    fn set_sheared(&mut self, sheared: bool) {
        let key = if self.name == BOGGED { "sheared" } else { "Sheared" };
        if sheared {
            self.common.extra.insert(key, Tag::Byte(1));
        } else {
            self.common.extra.0.remove(key);
        }
    }

    /// A snow golem wears its pumpkin unless it was sheared (`Pumpkin`, default true).
    pub(in crate::game) fn has_pumpkin(&self) -> bool {
        !matches!(self.common.extra.get("Pumpkin"), Some(Tag::Byte(0)))
    }

    /// `Shearable.readyForShearing`.
    pub(in crate::game) fn ready_for_shearing(&self) -> bool {
        if self.health <= 0.0 {
            return false;
        }
        match self.name {
            SHEEP => !self.is_sheared() && self.baby_ticks == 0,
            MOOSHROOM => self.baby_ticks == 0,
            SNOW_GOLEM => self.has_pumpkin(),
            BOGGED => !self.is_sheared(),
            _ => false,
        }
    }

    /// What the clients show of the shearing state of the species that have one.
    pub(in crate::game) fn shearing_pose(&self) -> Option<SpeciesPose> {
        match self.name {
            SHEEP => Some(SpeciesPose::Wool {
                color: self.sheep_color(),
                sheared: self.is_sheared(),
            }),
            SNOW_GOLEM => Some(SpeciesPose::Pumpkin(self.has_pumpkin())),
            BOGGED => Some(SpeciesPose::Sheared(self.is_sheared())),
            _ => None,
        }
    }
}

/// `SoundSource` ordinals: the shearing player (`Shearable.shear(level, PLAYERS, ..)`) and a
/// dispenser (`BLOCKS`).
const SOUND_SOURCE_PLAYERS: i32 = 7;
const SOUND_SOURCE_BLOCKS: i32 = 4;

impl Game {
    /// A sheep that is not sheared yields the wool of its colour; the other drops are the
    /// caller's (`entities/sheep`).
    pub(in crate::game) fn sheep_wool_drop(&self, id: i32) -> Option<&'static str> {
        let m = self.mobs.get(&id)?;
        (m.name == SHEEP && !m.is_sheared()).then(|| WOOL[usize::from(m.sheep_color())])
    }

    /// The shearing itself (`Shearable.shear`): the sound, the drops and the state change.
    /// A mooshroom turns into a cow.
    fn shear_mob(&mut self, id: i32, source: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        let (name, position, height) = (m.name, m.position, m.height);
        let at = |y: f64| Position { y: position.y + y, ..position };
        match name {
            SHEEP => {
                let table = format!("shearing/sheep/{}", DYES[usize::from(m.sheep_color())]);
                self.entity_sound(id, "entity.sheep.shear", position, source, 1.0, 1.0);
                self.drop_loot_table_from(Some(id), &table, at(1.0));
                self.mobs.get_mut(&id).unwrap().set_sheared(true);
            }
            MOOSHROOM => {
                let table = match m.common.extra.get_str("Type") {
                    Some("brown") => "shearing/mooshroom/brown",
                    _ => "shearing/mooshroom/red",
                };
                self.entity_sound(id, "entity.mooshroom.shear", position, source, 1.0, 1.0);
                if self.convert_mob_because(id, "minecraft:cow", "SHEARED").is_some() {
                    self.drop_loot_table_from(Some(id), table, at(1.0));
                }
            }
            SNOW_GOLEM => {
                self.entity_sound(id, "entity.snow_golem.shear", position, source, 1.0, 1.0);
                self.mobs
                    .get_mut(&id)
                    .unwrap()
                    .common
                    .extra
                    .insert("Pumpkin", Tag::Byte(0));
                // `spawnAtLocation(.., getEyeHeight())`; the golem's eye is 1.7 blocks up.
                self.drop_loot_table_from(Some(id), "shearing/snow_golem", at(height * 0.9));
            }
            BOGGED => {
                self.entity_sound(id, "entity.bogged.shear", position, source, 1.0, 1.0);
                self.drop_loot_table_from(Some(id), "shearing/bogged", at(height));
                self.mobs.get_mut(&id).unwrap().set_sheared(true);
            }
            _ => {}
        }
    }

    /// A right click with shears on a shearable mob. `None` when the click is not for the
    /// shearing (another handler goes on), `Some(done)` when it was consumed; `done` is true
    /// when the mob was sheared.
    pub(in crate::game) fn try_player_shear(&mut self, i: usize, target: i32, hand: Hand) -> Option<bool> {
        let slot = self.hand_slot(i, hand);
        let tool = self.players[i].inventory[slot].clone()?;
        if items::name(tool.item) != Some(SHEARS) {
            return None;
        }
        let m = self.mobs.get(&target)?;
        if !shearable(m.name) {
            return None;
        }
        // A sheared sheep consumes the click; the others hand it on.
        let ready = m.ready_for_shearing();
        let sheep = m.name == SHEEP;
        let p = &self.players[i];
        let eye = Position {
            y: p.position.y + eye_height(p.sneaking),
            ..p.position
        };
        let reach = if p.game_mode == GameMode::Creative { 8.0 } else { 6.0 };
        if m.health <= 0.0 || !within_box_range(eye, m.bbox(), reach) {
            return None;
        }
        if !ready {
            return sheep.then_some(false);
        }
        let player = p.profile.uuid.to_string();
        let mut nums = vec![f64::from(target), if hand == Hand::Main { 0.0 } else { 1.0 }];
        let mut stacks = vec![Some(tool)];
        if self.occur_stacks("player_shear_entity", vec![player], &mut nums, &mut stacks) {
            // Cancelled: the click still counts as handled and nothing changes.
            return Some(false);
        }
        if !self.mobs.get(&target).is_some_and(|m| m.ready_for_shearing()) {
            return Some(false);
        }
        let position = self.mobs[&target].position;
        self.shear_mob(target, SOUND_SOURCE_PLAYERS);
        self.game_event(
            super::super::sculk::GameEvent::Shear,
            [position.x, position.y, position.z],
            super::super::sculk::Source::entity(self.players[i].profile.uuid),
        );
        self.wear_hand_by(i, hand, 1);
        Some(true)
    }

    /// `ShearsDispenseItemBehavior.tryShearLivingEntity`: shears the first ready animal in the
    /// cell in front of the dispenser. The tool wears by one (and is gone when it breaks).
    pub(in crate::game) fn dispenser_shear(&mut self, pos: BlockPos, facing: crate::session::Face, stack: &mut ItemStack) -> bool {
        let cell = facing.offset(pos);
        let area = Bx {
            min: [f64::from(cell.x), f64::from(cell.y), f64::from(cell.z)],
            max: [
                f64::from(cell.x + 1),
                f64::from(cell.y + 1),
                f64::from(cell.z + 1),
            ],
        };
        let mut ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.ready_for_shearing() && m.bbox().intersects(&area))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        for id in ids {
            let mut nums = vec![
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(id),
            ];
            let mut stacks = vec![Some(stack.clone())];
            if self.occur_stacks("block_shear_entity", Vec::new(), &mut nums, &mut stacks) {
                continue;
            }
            if !self.mobs.get(&id).is_some_and(|m| m.ready_for_shearing()) {
                continue;
            }
            let position = self.mobs[&id].position;
            self.shear_mob(id, SOUND_SOURCE_BLOCKS);
            self.game_event(
                super::super::sculk::GameEvent::Shear,
                [position.x, position.y, position.z],
                super::super::sculk::Source::none(),
            );
            let max = items::max_damage(stack.item);
            if max > 0 {
                stack.damage += 1;
                if stack.damage >= max {
                    stack.count = 0;
                }
            }
            return true;
        }
        false
    }

    /// `EatBlockGoal` of a sheep. True while the animal is busy eating.
    pub(in crate::game) fn tick_sheep_graze(&mut self, id: i32) -> bool {
        let Some(m) = self.mobs.get(&id) else {
            return false;
        };
        if m.name != SHEEP || m.health <= 0.0 {
            return false;
        }
        let (position, baby) = (m.position, m.baby_ticks > 0);
        let started = m.beh.fauna.graze_since;
        if started != 0 {
            let elapsed = self.ticks.saturating_sub(started);
            if elapsed >= EAT_EFFECT_AT {
                self.mobs.get_mut(&id).unwrap().beh.fauna.graze_since = 0;
                self.sheep_ate(id);
                return false;
            }
            return true;
        }
        if self.rng.below(if baby { 50 } else { 1000 }) != 0 {
            return false;
        }
        let feet = BlockPos::new(
            position.x.floor() as i32,
            position.y.floor() as i32,
            position.z.floor() as i32,
        );
        let in_grass = self.block_at(feet).and_then(blocks::name) == Some("minecraft:short_grass");
        let below = BlockPos::new(feet.x, feet.y - 1, feet.z);
        let on_grass = self.block_at(below).and_then(blocks::name) == Some("minecraft:grass_block");
        if !in_grass && !on_grass {
            return false;
        }
        // Resynchronised as busy; the clock is shifted so that a start on tick 0 still counts.
        self.mobs.get_mut(&id).unwrap().beh.fauna.graze_since = self.ticks.max(1);
        self.mob_status(id, EntityStatus::Event(EAT_GRASS_EVENT));
        true
    }

    /// `Sheep.mobInteract` with a dye: an unsheared sheep takes the colour (`SheepDyeWoolEvent`: a plugin may
    /// change the colour or cancel) and the dye is used up. False when the click is not for the dyeing.
    pub(in crate::game) fn dye_sheep(&mut self, i: usize, id: i32, hand: Hand, color: u8) -> bool {
        let Some(m) = self.mobs.get(&id) else {
            return false;
        };
        if m.name != SHEEP || m.health <= 0.0 || m.is_sheared() || m.sheep_color() == color {
            return false;
        }
        let (position, mut color) = (m.position, color);
        if self.listening() {
            let player = self.players[i].profile.uuid.to_string();
            let mut nums = vec![f64::from(id), f64::from(color)];
            if self.occur("sheep_dye", vec![player], &mut nums) {
                // The click was handled (nothing happens), like CraftBukkit's early return.
                return true;
            }
            color = nums[1].clamp(0.0, 15.0) as u8;
        }
        let Some(m) = self.mobs.get_mut(&id) else {
            return false;
        };
        m.common.extra.insert("Color", Tag::Byte(color as i8));
        self.world_sound("item.dye.use", position, 1.0, 1.0);
        self.consume_hand_item(i, hand);
        true
    }

    /// The end of the meal: the grass goes (with `mob_griefing`) and the wool grows back.
    pub(in crate::game) fn sheep_ate(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        let position = m.position;
        let feet = BlockPos::new(
            position.x.floor() as i32,
            position.y.floor() as i32,
            position.z.floor() as i32,
        );
        let griefing = self.rule(composter_world::gamerules::Rule::MobGriefing);
        let in_grass = self.block_at(feet).and_then(blocks::name) == Some("minecraft:short_grass");
        let below = BlockPos::new(feet.x, feet.y - 1, feet.z);
        let on_grass = self.block_at(below).and_then(blocks::name) == Some("minecraft:grass_block");
        if !in_grass && !on_grass {
            return;
        }
        if griefing {
            let (at, old, new) = if in_grass {
                (feet, self.block_at(feet), BlockState::AIR)
            } else {
                (below, self.block_at(below), blocks::default_state("minecraft:dirt").unwrap_or(BlockState::AIR))
            };
            if let Some(old) = old {
                let chunk = at.chunk();
                for p in &mut self.players {
                    if p.sent_chunks.contains(&chunk) {
                        p.send(ViewUpdate::BlockBreakEffect { pos: at, state: old });
                    }
                }
            }
            self.apply_block_changes(&[(at, new)], ContainerFate::Discard);
        }
        // `SheepRegrowWoolEvent`: cancelling keeps the sheep sheared (a lamb still ages).
        let regrow = !(self.listening() && self.occur("sheep_regrow", Vec::new(), &mut vec![f64::from(id)]));
        if let Some(m) = self.mobs.get_mut(&id) {
            // `Sheep.ate`: the wool grows back and a lamb ages by 60 seconds.
            if regrow {
                m.set_sheared(false);
            }
            m.baby_ticks = m.baby_ticks.saturating_sub(60 * 20);
        }
    }
}

const WOOL: [&str; 16] = [
    "minecraft:white_wool",
    "minecraft:orange_wool",
    "minecraft:magenta_wool",
    "minecraft:light_blue_wool",
    "minecraft:yellow_wool",
    "minecraft:lime_wool",
    "minecraft:pink_wool",
    "minecraft:gray_wool",
    "minecraft:light_gray_wool",
    "minecraft:cyan_wool",
    "minecraft:purple_wool",
    "minecraft:blue_wool",
    "minecraft:brown_wool",
    "minecraft:green_wool",
    "minecraft:red_wool",
    "minecraft:black_wool",
];
