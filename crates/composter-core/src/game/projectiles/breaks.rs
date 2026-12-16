//! `Projectile.onHitBlock` -> `BlockState.onProjectileHit`: what a projectile does to the
//! block it strikes. Only the hooks governed by `projectiles_can_break_blocks` live here
//! (`ChorusFlowerBlock`, `DecoratedPotBlock`, and `SpeleothemBlock` for pointed dripstone).
use composter_data::blocks;
use composter_world::BlockPos;
use composter_world::gamerules::Rule;

use super::super::Game;
use crate::session::{GameMode, ProjectileKind};

/// A trident has to be faster than this to snap a pointed dripstone (`getDeltaMovement().length()`).
const DRIPSTONE_BREAK_SPEED: f64 = 0.6;

/// `EntityTypeTags.IMPACT_PROJECTILES` for the projectile kinds this server has.
fn is_impact_projectile(kind: ProjectileKind) -> bool {
    matches!(
        kind,
        ProjectileKind::Arrow
            | ProjectileKind::SpectralArrow
            | ProjectileKind::Trident
            | ProjectileKind::Snowball
            | ProjectileKind::Egg
            | ProjectileKind::Fireball
            | ProjectileKind::SmallFireball
            | ProjectileKind::DragonFireball
            | ProjectileKind::WitherSkull
            | ProjectileKind::DangerousWitherSkull
            | ProjectileKind::Firework
            | ProjectileKind::WindCharge
            | ProjectileKind::BreezeWindCharge
    )
}

impl Game {
    /// `Projectile.mayInteract`: a player owner needs the position to be inside the world
    /// border; a mob owner needs `mob_griefing`; an ownerless projectile always may.
    pub(in crate::game) fn projectile_may_interact(&self, owner: i32, pos: BlockPos) -> bool {
        if owner != 0 {
            if self
                .players
                .iter()
                .any(|p| p.entity_id == owner && !p.closing)
            {
                return self.in_border(f64::from(pos.x) + 0.5, f64::from(pos.z) + 0.5)
                    && !self.entity_under_spawn_protection(owner, pos);
            }
            if self.mobs.contains_key(&owner) {
                return self.rule(Rule::MobGriefing);
            }
        }
        true
    }

    /// `Projectile.mayBreak`: an impact projectile, the gamerule, and
    /// `canBreakBlockInAdventureMode` (only a non-adventure player owner, or no owner while the
    /// default game mode is not adventure; a mob owner never; no `can_break` predicate is
    /// modelled on projectiles, so an adventure owner never).
    fn projectile_may_break(&self, kind: ProjectileKind, owner: i32) -> bool {
        if !is_impact_projectile(kind) || !self.rule(Rule::ProjectilesCanBreakBlocks) {
            return false;
        }
        if owner != 0 {
            if let Some(player) = self
                .players
                .iter()
                .find(|p| p.entity_id == owner && !p.closing)
            {
                return player.game_mode != GameMode::Adventure;
            }
            if self.mobs.contains_key(&owner) {
                return false;
            }
        }
        self.config.default_game_mode != GameMode::Adventure
    }

    /// A projectile of `kind` shot by `owner` (0: none) flying at `speed` hit the block at `pos`.
    pub(in crate::game) fn projectile_hit_block(
        &mut self,
        kind: ProjectileKind,
        owner: i32,
        speed: f64,
        pos: BlockPos,
    ) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        let Some(name) = blocks::name(state) else {
            return;
        };
        if name == "minecraft:big_dripleaf" {
            self.dripleaf_projectile_hit(pos);
            return;
        }
        let breaks = match name {
            "minecraft:chorus_flower" | "minecraft:decorated_pot" => true,
            "minecraft:pointed_dripstone" => {
                kind == ProjectileKind::Trident && speed > DRIPSTONE_BREAK_SPEED
            }
            _ => false,
        };
        if !breaks
            || !self.projectile_may_interact(owner, pos)
            || !self.projectile_may_break(kind, owner)
        {
            return;
        }
        if name == "minecraft:decorated_pot"
            && let Some(cracked) = blocks::state_from_properties(
                name,
                &blocks::properties(state)
                    .map(|(k, v)| if k == "cracked" { (k, "true") } else { (k, v) })
                    .collect::<Vec<_>>(),
            )
        {
            // The pot cracks first, so it drops its shards instead of itself.
            self.put_block(pos, cracked);
        }
        self.api_break_naturally(pos, None, true);
    }
}
