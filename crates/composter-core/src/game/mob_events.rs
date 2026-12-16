//! Announcements about mobs and the player's dealings with them that the Bukkit bridge turns into
//! events: knockback, love mode, leads, bartering, bucketed mobs, thrown eggs, picked up arrows,
//! villager careers and reputation, dragon phases, spell casting, anger and entities pressing
//! plates (`EntityKnockbackEvent`, `EntityEnterLoveModeEvent`, `PlayerLeashEntityEvent`,
//! `PiglinBarterEvent`, `PlayerBucketEntityEvent`, `PlayerEggThrowEvent`, ...). Every helper does
//! nothing without an extension; the hot ones also ask [`crate::extension::interest`].

use uuid::Uuid;

use super::Game;
use crate::extension::interest;
use crate::session::{Hand, ItemStack, Velocity};

/// The hand as the bridge reads it (0 main, 1 off).
pub(super) fn hand_num(hand: Hand) -> f64 {
    match hand {
        Hand::Main => 0.0,
        Hand::Off => 1.0,
    }
}

/// What is knocked back: a player or a mob.
#[derive(Clone, Copy)]
pub(super) enum Knocked {
    Player(usize),
    Mob(i32),
}

impl Game {
    /// The uuid text of the player with entity id `id`, or an empty string for any other entity.
    pub(super) fn player_uuid_text(&self, id: i32) -> String {
        self.players
            .iter()
            .find(|p| p.entity_id == id && !p.closing)
            .map_or_else(String::new, |p| p.profile.uuid.to_string())
    }

    /// `EntityKnockbackEvent` (or `EntityKnockbackByEntityEvent` when `source` is a player) for a push
    /// with strength `force` whose unmodified direction is `raw` and whose result is `result`. The
    /// velocity to apply (a plugin may have replaced it); `None` when it was cancelled.
    pub(super) fn knockback_event(
        &mut self,
        who: Knocked,
        source: Option<Uuid>,
        force: f64,
        raw: Velocity,
        result: Velocity,
    ) -> Option<Velocity> {
        if !self.wants(interest::KNOCKBACK) {
            return Some(result);
        }
        let (target_uuid, target_id) = match who {
            Knocked::Player(i) => (self.players[i].profile.uuid.to_string(), self.players[i].entity_id),
            Knocked::Mob(id) => (String::new(), id),
        };
        let strs = vec![
            "ENTITY_ATTACK".to_owned(),
            target_uuid,
            source.map(|u| u.to_string()).unwrap_or_default(),
        ];
        let mut nums = vec![
            f64::from(target_id),
            force,
            raw.x,
            raw.y,
            raw.z,
            result.x,
            result.y,
            result.z,
        ];
        if self.occur("entity_knockback", strs, &mut nums) || nums.len() < 8 {
            return None;
        }
        Some(Velocity { x: nums[5], y: nums[6], z: nums[7] })
    }

    /// `EnderDragonChangePhaseEvent`: the phase id (the vanilla `EnderDragonPhase` id) to switch to, or
    /// `None` when a plugin vetoed the change.
    pub(super) fn dragon_phase_change(&mut self, id: i32, current: u8, new: u8) -> Option<u8> {
        if !self.listening() {
            return Some(new);
        }
        let mut nums = vec![f64::from(id), f64::from(current), f64::from(new)];
        if self.occur("dragon_change_phase", Vec::new(), &mut nums) {
            return None;
        }
        Some(nums.get(2).map_or(new, |n| (*n as i64).clamp(0, 10) as u8))
    }

    /// `EntityEnterLoveModeEvent` for the mob `mob` fed by `player`: the ticks of love, or `None` when
    /// a plugin cancelled it.
    pub(super) fn love_mode_ticks(&mut self, mob: i32, player: Uuid, ticks: u32) -> Option<u32> {
        if !self.listening() {
            return Some(ticks);
        }
        let mut nums = vec![f64::from(mob), f64::from(ticks)];
        if self.occur("entity_love_mode", vec![player.to_string()], &mut nums) {
            return None;
        }
        Some(nums.get(1).map_or(ticks, |t| t.max(0.0) as u32))
    }

    /// `PlayerLeashEntityEvent`: false when a plugin cancelled tying the lead of `player` to `target`.
    pub(super) fn player_leash_allowed(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        !self.listening() || {
            let uuid = self.players[i].profile.uuid.to_string();
            !self.occur("player_leash", vec![uuid], &mut vec![f64::from(target), hand_num(hand)])
        }
    }

    /// `PlayerUnleashEntityEvent`: false when a plugin cancelled taking the lead off `target`.
    pub(super) fn player_unleash_allowed(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        !self.listening() || {
            let uuid = self.players[i].profile.uuid.to_string();
            !self.occur("player_unleash", vec![uuid], &mut vec![f64::from(target), hand_num(hand)])
        }
    }

    /// `EntityUnleashEvent` (not cancellable) with the Bukkit `UnleashReason` name.
    pub(super) fn announce_unleash(&mut self, id: i32, reason: &'static str) {
        if self.listening() {
            self.occur("entity_unleash", vec![reason.to_owned()], &mut vec![f64::from(id)]);
        }
    }

    /// `PiglinBarterEvent`: `input` is what the piglin was given, `outcome` what it throws. The
    /// (possibly replaced) outcome; `None` when a plugin cancelled the barter.
    pub(super) fn piglin_barter(
        &mut self,
        id: i32,
        input: ItemStack,
        outcome: Vec<ItemStack>,
    ) -> Option<Vec<ItemStack>> {
        if !self.listening() {
            return Some(outcome);
        }
        let mut stacks: Vec<Option<ItemStack>> = std::iter::once(Some(input))
            .chain(outcome.iter().cloned().map(Some))
            .collect();
        if self.occur_stacks("piglin_barter", Vec::new(), &mut vec![f64::from(id)], &mut stacks) {
            return None;
        }
        // The first slot is the input; it cannot change.
        Some(stacks.into_iter().skip(1).flatten().collect())
    }

    /// `PlayerBucketEntityEvent` / `PlayerBucketFishEvent` for the mob `target` that `player` is about
    /// to catch with `bucket` (what the bucket becomes). False when a plugin cancelled it.
    pub(super) fn bucket_entity_allowed(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        original: &ItemStack,
        bucket: &ItemStack,
    ) -> bool {
        if !self.listening() {
            return true;
        }
        let uuid = self.players[i].profile.uuid.to_string();
        let mut stacks = vec![Some(original.clone()), Some(bucket.clone())];
        !self.occur_stacks(
            "player_bucket_entity",
            vec![uuid],
            &mut vec![f64::from(target), hand_num(hand)],
            &mut stacks,
        )
    }

    /// `PlayerPickupArrowEvent` for the arrow `arrow` (out of the projectile table while it ticks, so it is
    /// described) that `i` is about to pick up. False when a plugin cancelled it.
    pub(super) fn arrow_pickup_allowed(&mut self, i: usize, arrow: &super::projectiles::Projectile) -> bool {
        if !self.listening() {
            return true;
        }
        let uuid = self.players[i].profile.uuid.to_string();
        let strs = vec![uuid, arrow.kind.entity_name().to_owned(), arrow.uuid.to_string()];
        let p = arrow.position;
        let v = arrow.velocity;
        !self.occur_stacks(
            "player_pickup_arrow",
            strs,
            &mut vec![p.x, p.y, p.z, v.x, v.y, v.z],
            &mut vec![Some(arrow.stack.clone())],
        )
    }

    /// `PlayerEggThrowEvent` for the egg `egg` thrown by a player: `(hatching, hatches, index into types)`
    /// after the plugins had their say. `types` are the names a plugin may pick from (the event hands out
    /// an `EntityType`, which the bridge maps back to an index of this list).
    pub(super) fn egg_throw(
        &mut self,
        egg: &super::projectiles::Projectile,
        hatching: bool,
        hatches: u32,
        types: &[&str],
    ) -> (bool, u32, usize) {
        let uuid = self.player_uuid_text(egg.owner);
        if !self.listening() || uuid.is_empty() {
            return (hatching, hatches, 0);
        }
        let mut strs = vec![uuid, egg.uuid.to_string()];
        strs.extend(types.iter().map(|t| (*t).to_owned()));
        let (p, v) = (egg.position, egg.velocity);
        let mut nums = vec![f64::from(u8::from(hatching)), f64::from(hatches), 0.0, p.x, p.y, p.z, v.x, v.y, v.z];
        self.occur("player_egg_throw", strs, &mut nums);
        if nums.len() < 3 {
            return (hatching, hatches, 0);
        }
        let kind = (nums[2] as usize).min(types.len().saturating_sub(1));
        (nums[0] != 0.0, nums[1].clamp(0.0, 127.0) as u32, kind)
    }
    /// `StriderTemperatureChangeEvent`: false when a plugin vetoed the strider `id` starting (`shivering`)
    /// or stopping to shiver.
    pub(super) fn strider_temperature_allowed(&mut self, id: i32, shivering: bool) -> bool {
        !self.listening()
            || !self.occur("strider_temperature", Vec::new(), &mut vec![f64::from(id), f64::from(u8::from(shivering))])
    }

    /// `VillagerCareerChangeEvent`: the profession (its registry path) the villager `id` takes, or `None`
    /// when a plugin vetoed the change. `reason` is `EMPLOYED` or `LOSING_JOB`.
    pub(super) fn villager_career_change(
        &mut self,
        id: i32,
        profession: &'static str,
        reason: &'static str,
    ) -> Option<String> {
        if !self.listening() {
            return Some(profession.to_owned());
        }
        let mut strs = vec![reason.to_owned(), profession.to_owned()];
        let mut nums = vec![f64::from(id), -1.0];
        if self.occur("villager_career_change", std::mem::take(&mut strs), &mut nums) {
            return None;
        }
        // The profession a plugin picked comes back as the index into the vanilla list.
        let picked = nums.get(1).map_or(-1, |n| *n as i32);
        match usize::try_from(picked).ok().and_then(|p| super::trading::PROFESSIONS.get(p)) {
            Some(p) => Some(p.name().to_owned()),
            None => Some(profession.to_owned()),
        }
    }

    /// `VillagerReputationChangeEvent`: the value the gossip about `player` becomes (a plugin may have
    /// replaced it) or `None` when it was cancelled. `event` and `kind` are the Bukkit `ReputationEvent` and
    /// `ReputationType` names.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn villager_reputation_change(
        &mut self,
        id: i32,
        player: Uuid,
        event: &'static str,
        kind: &'static str,
        old: i32,
        new: i32,
        max: i32,
    ) -> Option<i32> {
        if !self.listening() {
            return Some(new);
        }
        let mut nums = vec![f64::from(id), f64::from(old), f64::from(new), f64::from(max)];
        if self.occur(
            "villager_reputation_change",
            vec![player.to_string(), event.to_owned(), kind.to_owned()],
            &mut nums,
        ) {
            return None;
        }
        Some(nums.get(2).map_or(new, |n| *n as i32))
    }

    /// `EntitySpellCastEvent` for the illager `id` casting `spell` (the Bukkit `Spell` name): false when
    /// a plugin cancelled it.
    pub(super) fn spell_cast_allowed(&mut self, id: i32, spell: &'static str) -> bool {
        !self.listening() || !self.occur("entity_spell_cast", vec![spell.to_owned()], &mut vec![f64::from(id)])
    }

    /// `PigZombieAngerEvent`: the anger of the zombified piglin `id` at `target` (a player uuid or none),
    /// `ticks` long; `None` when a plugin cancelled it.
    pub(super) fn pig_zombie_anger(&mut self, id: i32, target: Option<Uuid>, ticks: u64) -> Option<u64> {
        if !self.listening() {
            return Some(ticks);
        }
        let mut nums = vec![f64::from(id), ticks as f64];
        let strs = vec![target.map(|t| t.to_string()).unwrap_or_default()];
        if self.occur("pig_zombie_anger", strs, &mut nums) {
            return None;
        }
        Some(nums.get(1).map_or(ticks, |t| t.max(0.0) as u64))
    }

    /// `HorseJumpEvent`: the jump strength (0 to 100) after the plugins, or `None` when cancelled.
    pub(super) fn horse_jump(&mut self, horse: i32, strength: i32) -> Option<i32> {
        if !self.listening() {
            return Some(strength);
        }
        // `AbstractHorse.onPlayerJump`: the power of a jump packet.
        let power = if strength >= 90 { 1.0 } else { 0.4 + 0.4 * f64::from(strength) / 90.0 };
        let mut nums = vec![f64::from(horse), power];
        if self.occur("horse_jump", Vec::new(), &mut nums) {
            return None;
        }
        let new = nums.get(1).copied().unwrap_or(power);
        if (new - power).abs() < 1.0e-6 {
            return Some(strength);
        }
        Some(if new >= 1.0 { 100 } else { ((new - 0.4) * 90.0 / 0.4).round().clamp(0.0, 89.0) as i32 })
    }

    /// `EntityCombustByBlockEvent` for a fire block at `pos` setting entity `id` alight for `seconds`.
    /// The seconds after the plugins; `None` when cancelled. Only built while a plugin listens.
    pub(super) fn combust_by_block(&mut self, pos: composter_world::BlockPos, id: i32, seconds: f32) -> Option<f32> {
        if !self.wants(interest::COMBUST_BLOCK) {
            return Some(seconds);
        }
        let uuid = self.player_uuid_text(id);
        let mut nums = vec![
            f64::from(id),
            f64::from(seconds),
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
        ];
        if self.occur("entity_combust_by_block", vec![uuid], &mut nums) {
            return None;
        }
        Some(nums.get(1).map_or(seconds, |s| *s as f32))
    }

    /// `EntityInteractEvent` for the non-player entity `id` pressing the plate at `pos`: false when a
    /// plugin cancelled it (the entity then does not press).
    pub(super) fn entity_interact_allowed(&mut self, id: i32, pos: composter_world::BlockPos) -> bool {
        if !self.wants(interest::ENTITY_INTERACT) {
            return true;
        }
        !self.occur(
            "entity_interact",
            Vec::new(),
            &mut vec![f64::from(id), f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)],
        )
    }

    /// `EntityEnterBlockEvent`: false when a plugin cancelled the entity `id` entering the block at `pos`.
    pub(super) fn entity_enter_block_allowed(&mut self, id: i32, pos: composter_world::BlockPos) -> bool {
        !self.listening()
            || !self.occur(
                "entity_enter_block",
                Vec::new(),
                &mut vec![f64::from(id), f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)],
            )
    }

    /// `EntityPlaceEvent` for the entity `id` that `player` placed against `pos` (`face` as the core's
    /// `Face`): false when a plugin cancelled it and the caller must remove the entity again.
    pub(super) fn entity_place_allowed(
        &mut self,
        id: i32,
        i: usize,
        hand: Hand,
        pos: composter_world::BlockPos,
        face: composter_world::Face,
    ) -> bool {
        if !self.listening() {
            return true;
        }
        let uuid = self.players[i].profile.uuid.to_string();
        !self.occur(
            "entity_place",
            vec![uuid],
            &mut vec![
                f64::from(id),
                hand_num(hand),
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(face as u8),
            ],
        )
    }
}
