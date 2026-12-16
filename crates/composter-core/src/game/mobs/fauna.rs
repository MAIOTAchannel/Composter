//! Shared parts of the wild animals of `docs/parity/game/MOBS-5.md`: the transient state they
//! keep, the dispatch from `tick_wild`, and small helpers (loot table drops, tool wear).

use composter_data::items;

use super::super::Game;
use crate::session::{Hand, Position, Slot, SpeciesPose};

/// Transient state of the animals in the species files (none of it is saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct FaunaState {
    /// Armadillo: `DANGER_DETECTED_RECENTLY` lasts until this tick.
    pub danger_until: u64,
    /// Armadillo: the tick the current state began (`inStateTicks`).
    pub state_since: u64,
    /// Armadillo: the next tick a scared one may peek.
    pub next_peek: u64,
    /// Armadillo: the last living thing that hurt it (`getLastHurtByMob`).
    pub attacker: Option<uuid::Uuid>,
    pub fox: super::fox::FoxState,
    pub bee: super::bee::BeeState,
    pub llama: super::llama::LlamaState,
    pub frog: super::frog::FrogState,
    pub sniffer: super::sniffer::SnifferState,
    pub camel: super::camel::CamelState,
    pub strider: super::strider::StriderState,
    pub cat: super::cat_goals::CatState,
    pub swim: super::swim::SwimState,
    pub dolphin: super::dolphin::DolphinState,
    /// Axolotl: the tick its playing dead ends (0 when it is not).
    pub dead_until: u64,
    /// `RunAroundLikeCrazyGoal`: the spot an untamed, ridden mount runs to and the tick the run
    /// ends.
    pub buck: Option<([f64; 3], u64)>,
    /// Nautilus: the tick a ridden dash may be used again (`dashCooldown`, 40 ticks).
    pub dash_ready: u64,
    /// `DASH` is set for the first 5 ticks of the cooldown.
    pub dash_recent: bool,
    /// Zombie nautilus: the charge in progress.
    pub charge: super::nautilus::Charge,
    /// Newer mobs: ambientSoundTime.
    pub ambient_time: i32,
    /// Happy ghast: the home, the riders and the leash holder timer.
    pub ghast: super::happy_ghast::GhastState,
    /// Copper golem: the transport run.
    pub golem: super::copper_golem::Run,
    /// Sulfur cube: the fuse and the tick it may swallow again.
    pub cube_fuse: i32,
    pub cube_ready: u64,
    /// `PanicGoal`: the tick (plus one) of the last panic-causing hit and the run in progress.
    pub panic_hit: u64,
    pub panic: Option<super::panic::Run>,
    /// `AvoidEntityGoal`: the run in progress (see `avoid.rs`).
    /// `LivingEntity.lastHurtByMob` for a mob attacker: its UUID and the tick of the hit (see `revenge.rs`).
    pub revenge: Option<(uuid::Uuid, u64)>,
    /// Player kill credit takes precedence over a subsequent mob hit.
    pub player_credit_at: Option<u64>,
    /// Turtle: the home goal, the egg goal and the laying state (see `turtle.rs`).
    pub turtle: super::turtle::TurtleState,
    /// `FollowOwnerGoal.timeToRecalcPath` for the owner teleport: the tick of the next attempt.
    pub owner_teleport_at: u64,
    pub avoid: Option<super::avoid::AvoidRun>,
    /// Sheep: the tick the grazing began (0 when it is not eating).
    pub graze_since: u64,
    /// The stored attack target (see `targets.rs`).
    pub target: Option<uuid::Uuid>,
    /// `LeapAtTargetGoal`: the mob jumped at its target and has not landed yet (see `hunting.rs`).
    pub leaping: bool,
    /// Panda: sitting, lying on the back, rolling, sneezing, eating and the goals' cooldowns (see `panda.rs`).
    pub panda: super::panda_goals::PandaState,
}

impl super::Mob {
    /// What the clients are told about the species-specific state of this mob.
    pub(in crate::game) fn fauna_pose(&self) -> Option<SpeciesPose> {
        match self.name {
            super::armadillo::NAME => Some(SpeciesPose::State(self.armadillo_state_id())),
            super::fox::NAME => Some(self.fox_pose()),
            super::axolotl::NAME => Some(self.axolotl_pose()),
            super::bee::NAME => Some(self.bee_pose()),
            super::frog::NAME => Some(self.frog_pose()),
            super::sniffer::NAME => Some(self.sniffer_pose()),
            n if super::camel::is_camel(n) => Some(self.camel_pose()),
            _ if super::shearing::shearable(self.name) => self.shearing_pose(),
            _ => None,
        }
    }
}

impl Game {
    /// The per tick behaviour of the species in the files of this module. True when the species
    /// has used up the tick (the generic wander and bite is skipped).
    pub(super) fn tick_fauna(&mut self, id: i32) -> bool {
        match self.mobs[&id].name {
            super::armadillo::NAME => self.tick_armadillo(id),
            super::fox::NAME => self.tick_fox(id),
            super::axolotl::NAME => self.tick_axolotl(id),
            super::dolphin::NAME => self.tick_dolphin(id),
            n if super::llama::is_llama(n) => self.tick_llama(id),
            super::frog::NAME => self.tick_frog(id),
            super::sniffer::NAME => self.tick_sniffer(id),
            n if super::camel::is_camel(n) => self.tick_camel(id),
            super::frog::TADPOLE => self.tick_tadpole(id),
            super::happy_ghast::NAME => self.tick_happy_ghast(id),
            _ => false,
        }
    }

    /// Rolls a loot table at `position` and drops what it yields. True if the table exists.
    pub(in crate::game) fn drop_loot_table(&mut self, table: &str, position: Position) -> bool {
        self.drop_loot_table_from(None, table, position)
    }

    /// [drop_loot_table] for items the entity `dropper` drops itself (`EntityDropItemEvent`).
    pub(in crate::game) fn drop_loot_table_from(&mut self, dropper: Option<i32>, table: &str, position: Position) -> bool {
        let ctx = composter_data::loot_json::JsonContext {
            origin: Some([position.x, position.y, position.z]),
            ..Default::default()
        };
        let rolled = {
            let mut world = crate::game::loot_items::ChunkWorld::new(
                &self.chunks,
                &mut self.maps,
                &*self.generator,
                self.dim,
            );
            composter_data::loot_json::roll_table(table, &ctx, &mut world, &mut self.rng)
        };
        let Some(rolled) = rolled else {
            return false;
        };
        for stack in rolled {
            if let Some(item) = items::id(&stack.name) {
                self.drop_stack_from(dropper, position, item, stack.count);
            }
        }
        true
    }

    /// `ItemStack.hurtAndBreak(amount)` on the tool in a player's hand (Unbreaking aware,
    /// nothing in creative mode).
    pub(in crate::game) fn wear_hand_by(&mut self, i: usize, hand: Hand, amount: u32) {
        if self.players[i].game_mode == crate::session::GameMode::Creative {
            return;
        }
        let slot = self.hand_slot(i, hand);
        let Some(mut stack) = self.players[i].inventory[slot].clone() else {
            return;
        };
        let max = items::max_damage(stack.item);
        if max == 0 || stack.meta.as_ref().is_some_and(|m| m.unbreakable) {
            return;
        }
        let unbreaking = u32::from(super::super::inventory::enchant_level(
            &stack,
            "minecraft:unbreaking",
        ));
        let mut worn = 0;
        for _ in 0..amount {
            if self.rng.below(unbreaking + 1) == 0 {
                worn += 1;
            }
        }
        self.trigger_item_durability(i, &stack, stack.damage + worn);
        stack.damage += worn;
        self.players[i].put_slot(
            Slot::Inventory(slot as u8),
            (stack.damage < max).then_some(stack),
        );
    }
}
