//! Criterion triggers (`CriteriaTriggers`): the game events that advance advancement criteria.
//!
//! A game event builds a [`Ctx`] with what the vanilla trigger passes to its `matches` and calls
//! [`Game::fire_trigger`]. Every criterion of the data pack that listens to the trigger type and
//! is not yet obtained has its `conditions` judged generically from the JSON
//! ([`super::predicates`]); a field this module does not know fails the condition.
//!
//! Triggers the game fires: `inventory_changed`, `recipe_unlocked`, `recipe_crafted`, `tick`,
//! `location`, `player_killed_entity`, `entity_killed_player`, `player_hurt_entity`,
//! `entity_hurt_player`, `enter_block`, `changed_dimension`, `consume_item`, `placed_block`,
//! `item_used_on_block`, `player_interacted_with_entity`, `bred_animals`, `tame_animal`,
//! `villager_trade`, `enchanted_item`, `brewed_potion`, `effects_changed`, `slept_in_bed`,
//! `levitation`, `fall_from_height`, `started_riding`, `ride_entity_in_lava`,
//! `lightning_strike`, `hero_of_the_village`, `summoned_entity`, `cured_zombie_villager`,
//! `filled_bucket`, `shot_crossbow`, `killed_by_arrow`, `construct_beacon`,
//! `player_generates_container_loot` (chests and container vehicles).
//!
//! Also fired: `used_totem` (`totem.rs`), `used_ender_eye` (`ender_eye.rs`), `target_hit`
//! (`target_block.rs`), `thrown_item_picked_up_by_entity`, `thrown_item_picked_up_by_player` and
//! `allay_drop_item_on_block` (`mobs/allay.rs`).
//!
//! Held-use contacts also fire `spear_mobs` in `ranged/kinetic.rs`.
//! Additional triggers are dispatched by the relevant individual systems, including `avoid_vibration` and
//! `kill_mob_near_sculk_catalyst`, `channeled_lightning`,
//! `fall_after_explosion`, `nether_travel`, `slide_down_block`,
//! `crafter_recipe_crafted`, `player_sheared_equipment`, `bee_nest_destroyed`,
//! `item_durability_changed`.

use std::cell::OnceCell;

use composter_data::datapack;
use composter_world::{BlockPos, BlockState, ItemStack};
use serde_json::Value;

use super::Game;
use super::predicates::{
    EntityFacts, Env, LightningFacts, PlayerFacts, RaiderFacts, block_matches, condition_matches,
    entity_matches, in_range, item_matches,
};
use crate::session::Position;

/// What happened, as a trigger's `matches` sees it.
#[derive(Default)]
pub(super) struct Ctx {
    /// The `item` of the trigger: the consumed, shot, totem, bucket or enchanted stack.
    pub item: Option<ItemStack>,
    /// The entities of the trigger by the name of their condition field (`entity`, `child`, ...).
    pub entities: Vec<(&'static str, EntityFacts)>,
    /// `inventory_changed`: the changed stack, the whole inventory and the slot counts.
    pub inventory: Vec<ItemStack>,
    pub slots: Option<[i32; 3]>,
    /// `recipe_unlocked` / `recipe_crafted`: the recipe id with namespace.
    pub recipe: Option<String>,
    pub ingredients: Vec<ItemStack>,
    /// `changed_dimension`.
    pub from: Option<&'static str>,
    pub to: Option<&'static str>,
    /// The block of `enter_block` and the block `placed_block` / `item_used_on_block` is about.
    pub block: Option<BlockState>,
    /// The position of the block event (the centre of the block).
    pub origin: Option<[f64; 3]>,
    /// The tool of a block interaction.
    pub tool: Option<ItemStack>,
    /// `construct_beacon`: the pyramid level; `enchanted_item`: the level cost.
    pub level: Option<i32>,
    /// The start of a movement trigger and the duration of `levitation`.
    pub start: Option<[f64; 3]>,
    pub duration: Option<i32>,
    pub damage: Option<DamageFacts>,
    /// `brewed_potion`: the potion id.
    pub potion: Option<String>,
    /// `player_generates_container_loot`: the loot table that was rolled.
    pub loot_table: Option<String>,
    /// `effects_changed`: `(effect id, amplifier, duration)` of every active effect.
    pub effects: Vec<(String, i32, i32)>,
    /// `killed_by_arrow`: the weapon the arrow came from and the kinds killed in total.
    pub weapon: Option<ItemStack>,
    pub unique_kinds: Option<i32>,
    /// `target_hit`: the signal strength the projectile produced.
    pub signal: Option<i32>,
    /// `bee_nest_destroyed`: the bees inside the nest.
    pub bees: Option<i32>,
    /// `used_ender_eye`: the distance to the nearest stronghold.
    pub eye_distance: Option<f64>,
    /// Items caught by the fishing hook, including a hooked item entity.
    pub caught_items: Vec<ItemStack>,
    /// `item_durability_changed`: the remaining durability and the change (`old - new` damage).
    pub durability: Option<i32>,
    pub delta: Option<i32>,
    /// `spear_mobs`: how many mobs the spear stabbed.
    pub count: Option<i32>,
    /// `nether_travel` and `fall_after_explosion`: the cause entity of the explosion.
    pub cause: Option<EntityFacts>,
}

/// The named slots a `slots` predicate can ask a player about.
fn player_slots(p: &super::Player) -> Vec<(String, ItemStack)> {
    let mut slots = Vec::new();
    let mut put = |name: String, index: usize| {
        if let Some(stack) = p.inventory.get(index).cloned().flatten() {
            slots.push((name, stack));
        }
    };
    put("weapon.mainhand".to_owned(), usize::from(p.held));
    put("weapon.offhand".to_owned(), usize::from(crate::session::OFFHAND_SLOT));
    put("armor.feet".to_owned(), usize::from(crate::session::FEET_SLOT));
    put("armor.legs".to_owned(), usize::from(crate::session::FEET_SLOT) + 1);
    put("armor.chest".to_owned(), usize::from(crate::session::FEET_SLOT) + 2);
    put("armor.head".to_owned(), usize::from(crate::session::FEET_SLOT) + 3);
    for n in 0..9 {
        put(format!("hotbar.{n}"), n);
    }
    for n in 0..27 {
        put(format!("inventory.{n}"), 9 + n);
    }
    for n in 0..36 {
        put(format!("container.{n}"), n);
    }
    slots
}

/// The player behind the attack that is being applied to a mob.
#[derive(Clone)]
pub(super) struct AdvAttack {
    pub player: uuid::Uuid,
    /// The damage came from an arrow (`#minecraft:is_projectile`).
    pub arrow: bool,
    /// The bow or crossbow the arrow was fired from (`firedFromWeapon`).
    pub weapon: Option<ItemStack>,
    /// What the same arrow killed before (`piercedAndKilledEntities`); the new kill is added
    /// when `player_killed_entity` fires.
    pub kills: Vec<EntityFacts>,
}

/// A damage event as the `damage` and `killing_blow` predicates see it.
#[derive(Clone)]
pub(super) struct DamageFacts {
    pub dealt: f32,
    pub taken: f32,
    pub blocked: bool,
    /// Damage type tags without namespace (`is_projectile`, `is_fire`, ...).
    pub tags: Vec<&'static str>,
    pub direct: Option<EntityFacts>,
    pub source: Option<EntityFacts>,
}

fn cell_key(map: &serde_json::Map<String, Value>, key: &str) -> bool {
    map.contains_key(key)
}

impl Game {
    /// `EntityPredicate` facts of player `i`.
    pub(super) fn player_facts(&self, i: usize) -> EntityFacts {
        let p = &self.players[i];
        let at = p.position;
        let mut facts = EntityFacts::at("minecraft:player", at, p.dim.key());
        facts.biome = self.biome_at(block_of(at));
        facts.sneaking = p.sneaking;
        facts.sprinting = p.sprinting;
        facts.on_ground = p.on_ground;
        facts.on_fire = p.fire_ticks > 0;
        facts.mainhand = p.inventory[usize::from(p.held)].clone();
        facts.offhand = p.inventory[usize::from(crate::session::OFFHAND_SLOT)].clone();
        facts.feet = p.inventory[usize::from(crate::session::FEET_SLOT)].clone();
        facts.legs = p.inventory[usize::from(crate::session::FEET_SLOT) + 1].clone();
        facts.chest = p.inventory[usize::from(crate::session::FEET_SLOT) + 2].clone();
        facts.head = p.inventory[usize::from(crate::session::FEET_SLOT) + 3].clone();
        let below = BlockPos::new(at.x.floor() as i32, (at.y - 0.2).floor() as i32, at.z.floor() as i32);
        facts.stepping_on = self.block_at(below);
        if let Some(vehicle) = self.rides.vehicle(p.entity_id) {
            facts.vehicle = self.vehicle_facts(vehicle, p.entity_id).map(Box::new);
        }
        facts.effects = effect_facts(&p.effects);
        facts.player = Some(Box::new(PlayerFacts {
            gamemode: match p.game_mode {
                crate::session::GameMode::Survival => "survival",
                crate::session::GameMode::Creative => "creative",
                crate::session::GameMode::Adventure => "adventure",
                crate::session::GameMode::Spectator => "spectator",
            },
            level: p.xp.level,
            food: i32::from(p.food),
            saturation: p.saturation,
            // The recipe advancements are never asked about; skipping them keeps this cheap.
            advancements: p
                .advancements
                .iter()
                .filter(|(id, _)| !id.starts_with("recipes/"))
                .map(|(id, e)| {
                    (
                        format!("minecraft:{id}"),
                        e.done,
                        e.criteria.keys().cloned().collect(),
                    )
                })
                .collect(),
            looking_at: self.looked_at_facts(i).map(Box::new),
            recipes: p.recipe_book.known.iter().cloned().collect(),
            stats: self.player_stat_facts(i),
            input: [(p.sneaking, "sneak"), (p.sprinting, "sprint")]
                .into_iter()
                .filter_map(|(held, name)| held.then_some(name))
                .collect(),
        }));
        facts.slots = player_slots(p);
        facts.team = self.team_of(&p.profile.name);
        facts.velocity = Some([
            p.position.x - p.move_origin.x,
            p.position.y - p.move_origin.y,
            p.position.z - p.move_origin.z,
        ]);
        facts.fall_distance = p.fall_distance;
        facts.age = Some(self.ticks);
        facts
    }

    /// The scoreboard team that has `member`.
    fn team_of(&self, member: &str) -> Option<String> {
        self.world
            .scoreboard
            .teams
            .iter()
            .find(|t| t.members.contains(member))
            .map(|t| t.name.clone())
    }

    /// `LookingAtEntityPredicate`: the nearest mob on the line of sight within 100 blocks.
    fn looked_at_facts(&self, i: usize) -> Option<EntityFacts> {
        let p = &self.players[i];
        let eye = [
            p.position.x,
            p.position.y + super::mining::eye_height(p.sneaking),
            p.position.z,
        ];
        let (sin_yaw, cos_yaw) = f64::from(p.rotation.yaw).to_radians().sin_cos();
        let (sin_pitch, cos_pitch) = f64::from(p.rotation.pitch).to_radians().sin_cos();
        let reach = 100.0;
        let ray = [
            -sin_yaw * cos_pitch * reach,
            -sin_pitch * reach,
            cos_yaw * cos_pitch * reach,
        ];
        self.mobs
            .iter()
            .filter(|(_, m)| m.alive())
            .filter_map(|(&id, m)| {
                super::phys::ray_box(eye, ray, &m.bbox().inflate(0.0, 0.0, 0.0)).map(|t| (t, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .and_then(|(_, id)| self.mob_facts(id))
    }

    /// Facts of the vehicle (a mount, boat or minecart) `id` that `rider` sits on; the other
    /// riders are its passengers.
    fn vehicle_facts(&self, id: i32, rider: i32) -> Option<EntityFacts> {
        let mut facts = match self.mobs.get(&id) {
            Some(_) => self.mob_facts(id)?,
            None => {
                let vehicle = self.vehicles.get(&id)?;
                let mut facts = EntityFacts::at(vehicle.name, vehicle.position, self.dim.key());
                facts.biome = self.biome_at(block_of(vehicle.position));
                facts
            }
        };
        facts.passenger = self
            .rides
            .riders(id)
            .iter()
            .copied()
            .filter(|&other| other != rider)
            .find_map(|other| self.mob_facts(other))
            .map(Box::new);
        Some(facts)
    }

    /// `EntityPredicate` facts of the mob `id`.
    pub(super) fn mob_facts(&self, id: i32) -> Option<EntityFacts> {
        let mob = self.mobs.get(&id)?;
        let mut facts = EntityFacts::at(mob.name, mob.position, self.dim.key());
        facts.biome = self.biome_at(block_of(mob.position));
        facts.baby = mob.baby_ticks != 0;
        facts.on_fire = mob.ai.fire_ticks > 0;
        facts.on_ground = mob.on_ground;
        facts.effects = effect_facts(&mob.effects);
        facts.cube_size = (mob.size > 0).then_some(i32::from(mob.size));
        facts.raider = super::mobs::raids::is_raider_kind(mob.name).then(|| RaiderFacts {
            has_raid: mob.beh.raid_id.is_some(),
            is_captain: mob.beh.patrol_leader
                && mob.equipment("head") == Some("minecraft:white_banner"),
        });
        if mob.name == "minecraft:sheep" {
            facts.sheep_sheared = Some(matches!(
                mob.common.extra.get("Sheared"),
                Some(composter_nbt::Tag::Byte(b)) if *b != 0
            ));
        }
        let [mainhand, offhand, feet, legs, chest, head, _body, _saddle] = mob.equipment_stacks();
        (facts.mainhand, facts.offhand, facts.feet, facts.legs, facts.chest, facts.head) =
            (mainhand, offhand, feet, legs, chest, head);
        if facts.raider.is_some_and(|r| r.is_captain) {
            // The captain's banner stands in as a plain white banner; vanilla's is ominous.
            facts.head = ominous_banner();
        }
        facts.slots = [
            "weapon.mainhand",
            "weapon.offhand",
            "armor.feet",
            "armor.legs",
            "armor.chest",
            "armor.head",
        ]
        .into_iter()
        .zip(mob.equipment_stacks())
        .filter_map(|(name, stack)| Some((name.to_owned(), stack?)))
        .collect();
        facts.team = self.team_of(&mob.uuid.to_string());
        facts.velocity = Some([mob.velocity.x, mob.velocity.y, mob.velocity.z]);
        facts.age = Some(self.ticks);
        facts.components = mob_components(mob);
        facts.nbt = self
            .entity_nbt(super::commands::selector::Ent::Mob(id))
            .map(composter_nbt::Tag::Compound);
        Some(facts)
    }

    /// Judges one criterion's `conditions` against the event.
    pub(super) fn conditions_hold(
        &self,
        i: usize,
        kind: &str,
        conditions: Option<&Value>,
        ctx: &Ctx,
        player: &OnceCell<EntityFacts>,
    ) -> bool {
        let Some(map) = conditions.and_then(Value::as_object) else {
            return true;
        };
        let p = &self.players[i];
        let dimension = p.dim.key();
        let block_at = |x: i32, y: i32, z: i32| self.block_at(BlockPos::new(x, y, z));
        let biome_at = |x: i32, y: i32, z: i32| self.biome_at(BlockPos::new(x, y, z));
        let structures_at = |x: i32, y: i32, z: i32| self.structures_at_loaded(x, y, z);
        let light_at = |x: i32, y: i32, z: i32| composter_blocks::BlockView::raw_brightness(self, BlockPos::new(x, y, z));
        let origin_of_player = [p.position.x, p.position.y, p.position.z];
        macro_rules! env_for {
            ($this:expr, $origin:expr) => {
                Env {
                    this: $this,
                    origin: $origin,
                    dimension,
                    tool: ctx.tool.as_ref(),
                    block: ctx.block,
                    block_at: &block_at,
                    biome_at: &biome_at,
                    structures_at: &structures_at,
                    light_at: &light_at,
                }
            };
        }
        map.iter().all(|(key, value)| {
            // Several entities may share a condition field (`bystander`): any of them may match.
            let mut named = ctx.entities.iter().filter(|(name, _)| name == key).peekable();
            if named.peek().is_some() {
                return named.any(|(_, facts)| {
                    condition_matches(value, &env_for!(Some(facts), origin_of_player))
                });
            }
            match key.as_str() {
                "player" => {
                    let facts = player.get_or_init(|| self.player_facts(i));
                    condition_matches(value, &env_for!(Some(facts), origin_of_player))
                }
                "item" if kind == "fishing_rod_hooked" => ctx.caught_items.iter().any(|s| item_matches(value, s)),
                "item" => ctx.item.as_ref().is_some_and(|s| item_matches(value, s)),
                "rod" => ctx.tool.as_ref().is_some_and(|s| item_matches(value, s)),
                "items" if kind == "inventory_changed" => self.inventory_items_match(value, ctx),
                "slots" => ctx.slots.is_some_and(|[full, empty, occupied]| {
                    value.as_object().is_some_and(|m| {
                        m.iter().all(|(k, range)| match k.as_str() {
                            "full" => in_range(f64::from(full), range),
                            "empty" => in_range(f64::from(empty), range),
                            "occupied" => in_range(f64::from(occupied), range),
                            _ => false,
                        })
                    })
                }),
                "recipes" => ctx.recipe.as_ref().is_some_and(|r| match value {
                    Value::String(s) => s == r,
                    Value::Array(list) => list.iter().any(|v| v.as_str() == Some(r)),
                    _ => false,
                }),
                "ingredients" => value.as_array().is_some_and(|preds| {
                    preds
                        .iter()
                        .all(|pred| ctx.ingredients.iter().any(|s| item_matches(pred, s)))
                }),
                "from" => value.as_str().is_some_and(|d| Some(strip(d)) == ctx.from.map(strip)),
                "to" => value.as_str().is_some_and(|d| Some(strip(d)) == ctx.to.map(strip)),
                "level" | "levels" => ctx.level.is_some_and(|l| in_range(f64::from(l), value)),
                "durability" => ctx.durability.is_some_and(|d| in_range(f64::from(d), value)),
                "delta" => ctx.delta.is_some_and(|d| in_range(f64::from(d), value)),
                "count" => ctx
                    .count
                    .is_some_and(|n| value.as_i64().is_some_and(|need| need > 0 && i64::from(n) >= need)),
                "cause" => ctx.cause.as_ref().is_some_and(|facts| {
                    condition_matches(value, &env_for!(Some(facts), origin_of_player))
                }),
                "duration" => ctx.duration.is_some_and(|d| in_range(f64::from(d), value)),
                "num_bees_inside" => ctx.bees.is_some_and(|n| in_range(f64::from(n), value)),
                "blocks" => ctx.block.is_some_and(|b| {
                    block_matches(&serde_json::json!({ "blocks": value }), b)
                }),
                "state" => ctx.block.is_some_and(|b| {
                    block_matches(&serde_json::json!({ "state": value }), b)
                }),
                "location" => {
                    let origin = ctx.origin.unwrap_or(origin_of_player);
                    let facts = player.get_or_init(|| self.player_facts(i));
                    condition_matches(value, &env_for!(Some(facts), origin))
                }
                "start_position" => ctx.start.is_some_and(|s| {
                    let env = env_for!(None, origin_of_player);
                    super::predicates::location_at(value, &env, s)
                }),
                "distance" if ctx.eye_distance.is_some() => {
                    ctx.eye_distance.is_some_and(|d| in_range(d, value))
                }
                "distance" => ctx.start.is_some_and(|s| {
                    let at = p.position;
                    super::predicates::distance_between(value, s, [at.x, at.y, at.z])
                }),
                "signal_strength" => ctx
                    .signal
                    .is_some_and(|s| in_range(f64::from(s), value)),
                "damage" => ctx
                    .damage
                    .as_ref()
                    .is_some_and(|d| self.damage_matches(value, d, p.position)),
                "killing_blow" => ctx
                    .damage
                    .as_ref()
                    .is_some_and(|d| self.damage_source_matches(value, d, p.position)),
                "loot_table" => ctx.loot_table.as_ref().is_some_and(|table| match value {
                    Value::String(s) => strip(s) == strip(table),
                    _ => false,
                }),
                "potion" => ctx.potion.as_ref().is_some_and(|potion| match value {
                    Value::String(s) => strip(s) == strip(potion),
                    _ => false,
                }),
                "effects" => value.as_object().is_some_and(|wanted| {
                    wanted.iter().all(|(name, spec)| {
                        ctx.effects.iter().any(|(effect, amplifier, duration)| {
                            strip(effect) == strip(name)
                                && (!cell_key(spec.as_object().unwrap_or(&Default::default()), "amplifier") || in_range(f64::from(*amplifier), &spec["amplifier"]))
                                && (spec["duration"].is_null()
                                    || in_range(f64::from(*duration), &spec["duration"]))
                        })
                    })
                }),
                "fired_from_weapon" => ctx
                    .weapon
                    .as_ref()
                    .is_some_and(|w| item_matches(value, w)),
                "unique_entity_types" => ctx
                    .unique_kinds
                    .is_some_and(|n| in_range(f64::from(n), value)),
                "victims" => value.as_array().is_some_and(|preds| {
                    preds.iter().all(|pred| {
                        ctx.entities.iter().any(|(name, facts)| {
                            *name == "victim" && {
                                let env = env_for!(Some(facts), origin_of_player);
                                condition_matches(pred, &env)
                            }
                        })
                    })
                }),
                _ => false,
            }
        })
    }

    /// `InventoryChangeTrigger.TriggerInstance.matches` for `items`.
    fn inventory_items_match(&self, value: &Value, ctx: &Ctx) -> bool {
        let Some(preds) = value.as_array() else {
            return false;
        };
        match preds.as_slice() {
            [] => true,
            [one] => ctx.item.as_ref().is_some_and(|s| item_matches(one, s)),
            many => {
                let mut open: Vec<&Value> = many.iter().collect();
                for stack in &ctx.inventory {
                    open.retain(|pred| !item_matches(pred, stack));
                    if open.is_empty() {
                        return true;
                    }
                }
                open.is_empty()
            }
        }
    }

    /// `DamagePredicate`.
    fn damage_matches(&self, pred: &Value, d: &DamageFacts, origin: Position) -> bool {
        let Some(map) = pred.as_object() else {
            return false;
        };
        map.iter().all(|(key, value)| match key.as_str() {
            "dealt" => in_range(f64::from(d.dealt), value),
            "taken" => in_range(f64::from(d.taken), value),
            "blocked" => value.as_bool() == Some(d.blocked),
            "type" => self.damage_source_matches(value, d, origin),
            "source_entity" => self.facts_match(value, d.source.as_ref(), origin),
            _ => false,
        })
    }

    /// `DamageSourcePredicate`.
    fn damage_source_matches(&self, pred: &Value, d: &DamageFacts, origin: Position) -> bool {
        let Some(map) = pred.as_object() else {
            return false;
        };
        map.iter().all(|(key, value)| match key.as_str() {
            "tags" => value.as_array().is_some_and(|tags| {
                tags.iter().all(|tag| {
                    let id = tag["id"].as_str().map(|id| strip(id.trim_start_matches('#')));
                    let expected = tag["expected"].as_bool().unwrap_or(true);
                    id.is_some_and(|id| d.tags.contains(&id) == expected)
                })
            }),
            "direct_entity" => self.facts_match(value, d.direct.as_ref(), origin),
            "source_entity" => self.facts_match(value, d.source.as_ref(), origin),
            _ => false,
        })
    }

    /// An `EntityPredicate` against optional facts.
    fn facts_match(&self, pred: &Value, facts: Option<&EntityFacts>, origin: Position) -> bool {
        let block_at = |x: i32, y: i32, z: i32| self.block_at(BlockPos::new(x, y, z));
        let biome_at = |x: i32, y: i32, z: i32| self.biome_at(BlockPos::new(x, y, z));
        let structures_at = |x: i32, y: i32, z: i32| self.structures_at_loaded(x, y, z);
        let light_at = |x: i32, y: i32, z: i32| composter_blocks::BlockView::raw_brightness(self, BlockPos::new(x, y, z));
        let env = Env {
            this: facts,
            origin: [origin.x, origin.y, origin.z],
            dimension: self.dim.key(),
            tool: None,
            block: None,
            block_at: &block_at,
            biome_at: &biome_at,
            structures_at: &structures_at,
            light_at: &light_at,
        };
        facts.is_some_and(|f| entity_matches(pred, &env, f))
    }

    /// Advances every criterion of trigger type `kind` that the event satisfies.
    pub(super) fn fire_trigger(&mut self, i: usize, kind: &str, ctx: &Ctx) {
        #[cfg(test)]
        self.fired_triggers.push(kind.to_owned());
        let entries = datapack::trigger_entries(kind);
        if entries.is_empty() || i >= self.players.len() || self.players[i].closing {
            return;
        }
        let player = OnceCell::new();
        let mut hits: Vec<(&'static str, &'static str)> = Vec::new();
        for entry in entries {
            if self.players[i]
                .advancements
                .get(entry.advancement)
                .is_some_and(|p| p.done || p.criteria.contains_key(entry.criterion))
            {
                continue;
            }
            if self.conditions_hold(i, kind, entry.conditions, ctx, &player) {
                hits.push((entry.advancement, entry.criterion));
            }
        }
        for (advancement, criterion) in hits {
            self.award_criterion(i, advancement, criterion);
        }
    }

    /// `ServerPlayer`'s inventory listener: fires `inventory_changed` for the player inventory
    /// slots in `bits` (the stacks now in them).
    pub(super) fn trigger_inventory_changed(&mut self, i: usize, bits: u64) {
        if datapack::trigger_entries("inventory_changed").is_empty() {
            return;
        }
        let inventory: Vec<ItemStack> = self.players[i].inventory.iter().flatten().cloned().collect();
        let (mut full, mut empty, mut occupied) = (0, 0, 0);
        for slot in &self.players[i].inventory {
            match slot {
                None => empty += 1,
                Some(stack) => {
                    occupied += 1;
                    let max = composter_data::items::max_stack_size(stack.item);
                    if stack.count >= if max == 0 { 64 } else { max } {
                        full += 1;
                    }
                }
            }
        }
        for slot in 0..crate::session::INVENTORY_SLOTS {
            if bits >> slot & 1 == 0 {
                continue;
            }
            let ctx = Ctx {
                item: self.players[i].inventory[usize::from(slot)].clone(),
                inventory: inventory.clone(),
                slots: Some([full, empty, occupied]),
                ..Ctx::default()
            };
            self.fire_trigger(i, "inventory_changed", &ctx);
        }
    }

    fn attack_damage(&self, attack: &AdvAttack, i: usize, dealt: f32, taken: f32) -> DamageFacts {
        DamageFacts {
            dealt,
            taken,
            blocked: false,
            tags: if attack.arrow {
                vec!["is_projectile"]
            } else {
                Vec::new()
            },
            direct: (!attack.arrow).then(|| self.player_facts(i)),
            source: Some(self.player_facts(i)),
        }
    }

    /// `PlayerHurtEntityTrigger`: a player's attack hurt the mob `target`.
    pub(super) fn trigger_player_hurt_entity(&mut self, target: i32, dealt: f32, taken: f32) {
        let Some(attack) = self.adv_attacker.clone() else {
            return;
        };
        let (Some(i), Some(victim)) = (self.player_index(attack.player), self.mob_facts(target)) else {
            return;
        };
        let ctx = Ctx {
            entities: vec![("entity", victim)],
            damage: Some(self.attack_damage(&attack, i, dealt, taken)),
            ..Ctx::default()
        };
        self.fire_trigger(i, "player_hurt_entity", &ctx);
    }

    /// `KilledTrigger` and `KilledByArrowTrigger`: a player's attack killed the mob `target`.
    pub(super) fn trigger_player_killed_entity(&mut self, target: i32) {
        let Some(attack) = self.adv_attacker.clone() else {
            return;
        };
        let (Some(i), Some(victim)) = (self.player_index(attack.player), self.mob_facts(target)) else {
            return;
        };
        let ctx = Ctx {
            entities: vec![("entity", victim.clone())],
            damage: Some(self.attack_damage(&attack, i, 0.0, 0.0)),
            ..Ctx::default()
        };
        self.fire_trigger(i, "player_killed_entity", &ctx);
        if attack.arrow {
            // `AbstractArrow`: everything this arrow killed so far, the victim last.
            let mut kills = attack.kills.clone();
            kills.push(victim);
            let mut kinds: Vec<&str> = kills.iter().map(|k| k.kind.as_str()).collect();
            kinds.sort_unstable();
            kinds.dedup();
            let ctx = Ctx {
                entities: kills.iter().cloned().map(|k| ("victim", k)).collect(),
                unique_kinds: Some(kinds.len() as i32),
                weapon: attack.weapon.clone(),
                ..Ctx::default()
            };
            self.fire_trigger(i, "killed_by_arrow", &ctx);
            if let Some(live) = self.adv_attacker.as_mut() {
                live.kills = kills;
            }
        }
    }

    /// `EntityHurtPlayerTrigger` and `entity_killed_player`: a mob damaged or killed player `i`
    /// with a melee attack.
    pub(super) fn trigger_mob_attack(
        &mut self,
        i: usize,
        attacker: uuid::Uuid,
        dealt: f32,
        taken: f32,
        killed: bool,
    ) {
        let Some(mob) = self
            .mobs
            .iter()
            .find(|(_, m)| m.uuid == attacker)
            .map(|(id, _)| *id)
        else {
            return;
        };
        let Some(facts) = self.mob_facts(mob) else {
            return;
        };
        let damage = DamageFacts {
            dealt,
            taken,
            blocked: false,
            tags: Vec::new(),
            direct: Some(facts.clone()),
            source: Some(facts.clone()),
        };
        let ctx = Ctx {
            entities: vec![("entity", facts)],
            damage: Some(damage),
            ..Ctx::default()
        };
        let kind = if killed { "entity_killed_player" } else { "entity_hurt_player" };
        self.fire_trigger(i, kind, &ctx);
    }

    /// `ServerPlayer.onEffectsChanged`: `effects_changed` with every active effect.
    pub(super) fn trigger_effects_changed(&mut self, i: usize) {
        if datapack::trigger_entries("effects_changed").is_empty() {
            return;
        }
        let effects = self.players[i]
            .effects
            .iter()
            .filter_map(|e| {
                let def = composter_data::alchemy::effect(e.effect)?;
                Some((
                    format!("minecraft:{}", def.name),
                    i32::from(e.amplifier),
                    e.duration,
                ))
            })
            .collect();
        self.fire_trigger(
            i,
            "effects_changed",
            &Ctx {
                effects,
                ..Default::default()
            },
        );
    }

    /// `PlayerTrigger`s fired every tick (`tick`, `location`).
    pub(super) fn tick_triggers(&mut self, i: usize) {
        if std::mem::take(&mut self.players[i].adv_sync.login_scan) {
            let filled = (0..crate::session::INVENTORY_SLOTS)
                .filter(|&slot| self.players[i].inventory[usize::from(slot)].is_some())
                .fold(0u64, |bits, slot| bits | 1 << slot);
            self.trigger_inventory_changed(i, filled);
        }
        let ctx = Ctx::default();
        self.fire_trigger(i, "tick", &ctx);
        self.track_movement_triggers(i);
        if !datapack::trigger_entries("enter_block").is_empty() {
            // `Entity.checkInsideBlocks`: the block at the feet.
            let feet = block_of(self.players[i].position);
            if let Some(block) = self.block_at(feet) {
                self.fire_trigger(
                    i,
                    "enter_block",
                    &Ctx {
                        block: Some(block),
                        origin: Some([
                            f64::from(feet.x) + 0.5,
                            f64::from(feet.y) + 0.5,
                            f64::from(feet.z) + 0.5,
                        ]),
                        ..Default::default()
                    },
                );
            }
        }
        // `ServerPlayer.tickCount % 20 == 0`
        if self.ticks.is_multiple_of(20) {
            self.fire_trigger(i, "location", &ctx);
        }
    }
}

fn strip(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// `(effect id, amplifier, duration)` of active effects, for the `effects` predicate.
fn effect_facts(effects: &[composter_world::EffectInstance]) -> Vec<(String, i32, i32)> {
    effects
        .iter()
        .filter_map(|e| {
            let def = composter_data::alchemy::effect(e.effect)?;
            Some((format!("minecraft:{}", def.name), i32::from(e.amplifier), e.duration))
        })
        .collect()
}

/// `Raid.getOminousBannerInstance`: a white banner with the eight patterns and the item name.
pub(in crate::game) fn ominous_banner() -> Option<ItemStack> {
    use composter_nbt::{Compound, Tag};
    const PATTERNS: [(&str, &str); 8] = [
        ("cyan", "rhombus"),
        ("light_gray", "stripe_bottom"),
        ("gray", "stripe_center"),
        ("light_gray", "border"),
        ("black", "stripe_middle"),
        ("light_gray", "half_horizontal"),
        ("light_gray", "circle"),
        ("black", "border"),
    ];
    let patterns = PATTERNS
        .iter()
        .map(|(color, pattern)| {
            Tag::Compound(
                Compound::new()
                    .with("color", Tag::string(*color))
                    .with("pattern", Tag::string(format!("minecraft:{pattern}"))),
            )
        })
        .collect();
    let components = Compound::new()
        .with("minecraft:banner_patterns", Tag::List(patterns))
        .with(
            "minecraft:item_name",
            Tag::Compound(Compound::new().with("translate", Tag::string("block.minecraft.ominous_banner"))),
        );
    let mut stack = ItemStack::new(composter_data::items::id("minecraft:white_banner")?, 1);
    stack.meta = Some(std::sync::Arc::new(composter_world::ItemMeta {
        disk_components: Some(composter_world::ItemDiskComponents::from_nbt(components).ok()?),
        ..Default::default()
    }));
    Some(stack)
}

/// The dye names in colour order (`DyeColor.getId`).
const DYES: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray",
    "cyan", "purple", "blue", "brown", "green", "red", "black",
];

/// The data components of a mob (`cat/variant`, `frog/variant`, `sheep/color`, ...) read from
/// its saved fields.
fn mob_components(mob: &super::mobs::Mob) -> Vec<(String, Value)> {
    let short = strip(mob.name);
    let mut out = Vec::new();
    let extra = &mob.common.extra;
    for key in ["variant", "Variant", "Type"] {
        if let Some(variant) = extra.get_str(key) {
            let variant = format!("minecraft:{}", strip(variant));
            out.push((format!("minecraft:{short}/variant"), Value::String(variant)));
            break;
        }
    }
    if let Some(variant) = mob.chicken_variant {
        let id = match variant {
            crate::session::ChickenVariant::Temperate => "temperate",
            crate::session::ChickenVariant::Cold => "cold",
            crate::session::ChickenVariant::Warm => "warm",
        };
        out.push((
            "minecraft:chicken/variant".to_owned(),
            Value::String(format!("minecraft:{id}")),
        ));
    }
    let color = |key: &str| match extra.get(key) {
        Some(composter_nbt::Tag::Byte(c)) => DYES.get(usize::from(*c as u8)).copied(),
        _ => None,
    };
    match short {
        "sheep" => {
            if let Some(c) = color("Color") {
                out.push(("minecraft:sheep/color".to_owned(), Value::String(c.to_owned())));
            }
        }
        "cat" | "wolf" => {
            if let Some(c) = color("CollarColor") {
                out.push((format!("minecraft:{short}/collar"), Value::String(c.to_owned())));
            }
        }
        _ => {}
    }
    out
}

pub(super) fn block_of(p: Position) -> BlockPos {
    BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32)
}

impl Game {
    #[cfg(test)]
    pub(super) fn track_movement_triggers_for_test(&mut self, i: usize) {
        self.track_movement_triggers(i);
    }

    /// `ServerPlayer.tick` after `tick`: `levitation`, the start of a fall and `ride_entity_in_lava`.
    fn track_movement_triggers(&mut self, i: usize) {
        let p = &self.players[i];
        let at = p.position;
        let levitating = super::effects::level(&p.effects, super::effects::ids::LEVITATION).is_some();
        if !levitating {
            self.players[i].adv_sync.levitation = None;
        } else if let Some((start, began)) = self.players[i].adv_sync.levitation {
            let ctx = Ctx {
                start: Some([start.x, start.y, start.z]),
                duration: Some(self.ticks.saturating_sub(began) as i32),
                ..Ctx::default()
            };
            self.fire_trigger(i, "levitation", &ctx);
        }
        // `trackStartFallingPosition`; a fall that ended some other way forgets its start.
        let p = &self.players[i];
        if p.fall_distance > 0.0 && p.adv_sync.fall_start.is_none() {
            self.players[i].adv_sync.fall_start = Some(at);
            self.players[i].adv_sync.fall_started_now = true;
        } else if p.fall_distance <= 0.0 && p.adv_sync.fall_start.is_some() {
            self.players[i].adv_sync.fall_start = None;
        }
        // `trackStartFallingPosition`: an explosion's impact is forgotten once a fall begins.
        if let (Some(start), Some((impact, cause))) = (
            self.players[i].adv_sync.fall_start,
            self.players[i].adv_sync.explosion,
        ) && self.players[i].adv_sync.fall_started_now
        {
            if impact.y <= start.y {
                let ctx = Ctx {
                    start: Some([impact.x, impact.y, impact.z]),
                    cause: cause.map(|kind| EntityFacts::at(kind, impact, self.players[i].dim.key())),
                    ..Ctx::default()
                };
                self.fire_trigger(i, "fall_after_explosion", &ctx);
            }
            self.players[i].adv_sync.explosion = None;
        }
        self.players[i].adv_sync.fall_started_now = false;
        self.track_honey_slide(i);
        // `trackEnteredOrExitedLavaOnVehicle`.
        let id = self.players[i].entity_id;
        let in_lava = self.rides.vehicle(id).is_some_and(|vehicle| self.entity_in_lava(vehicle));
        if in_lava {
            match self.players[i].adv_sync.lava_ride {
                None => self.players[i].adv_sync.lava_ride = Some(at),
                Some(start) => {
                    let ctx = Ctx {
                        start: Some([start.x, start.y, start.z]),
                        ..Ctx::default()
                    };
                    self.fire_trigger(i, "ride_entity_in_lava", &ctx);
                }
            }
        } else {
            self.players[i].adv_sync.lava_ride = None;
        }
    }

    /// Whether the mob or vehicle `id` stands in lava (`Entity.isInLava`, at its feet).
    fn entity_in_lava(&self, id: i32) -> bool {
        let position = self
            .mobs
            .get(&id)
            .map(|m| m.position)
            .or_else(|| self.vehicles.get(&id).map(|v| v.position));
        position
            .and_then(|at| self.block_at(block_of(at)))
            .is_some_and(super::fluids::is_lava)
    }

    /// `ServerPlayer.onEffectAdded`: remembers where levitation began.
    pub(super) fn levitation_started(&mut self, i: usize) {
        let at = self.players[i].position;
        let ticks = self.ticks;
        self.players[i].adv_sync.levitation.get_or_insert((at, ticks));
    }

    /// `HoneyBlock.entityInside`: a player sliding down the side of a honey block fires
    /// `slide_down_block` once a second (game time divisible by 20).
    fn track_honey_slide(&mut self, i: usize) {
        if !self.ticks.is_multiple_of(20) {
            return;
        }
        let p = &self.players[i];
        if p.on_ground || p.dead {
            return;
        }
        let dy = p.position.y - p.move_origin.y;
        // `getOldDeltaY(deltaMovement.y) >= -0.08`: not falling fast enough.
        if dy / f64::from(0.98_f32) + 0.08 >= -0.08 {
            return;
        }
        let area = super::items::player_box(p);
        let (x, y, z) = (p.position.x, p.position.y, p.position.z);
        let honey = composter_data::blocks::default_state("minecraft:honey_block");
        let mut touched = Vec::new();
        for bx in area.min[0].floor() as i32..=area.max[0].floor() as i32 {
            for by in area.min[1].floor() as i32..=area.max[1].floor() as i32 {
                for bz in area.min[2].floor() as i32..=area.max[2].floor() as i32 {
                    let pos = BlockPos::new(bx, by, bz);
                    let Some(state) = self.block_at(pos).filter(|s| Some(*s) == honey) else {
                        continue;
                    };
                    // `isSlidingDown`: below the top of the block and touching its side.
                    let overlap = 0.4375 + f64::from(0.6_f32) / 2.0;
                    let ex = (f64::from(bx) + 0.5 - x).abs();
                    let ez = (f64::from(bz) + 0.5 - z).abs();
                    if y <= f64::from(by) + 0.9375 - 1.0e-7
                        && (ex + 1.0e-7 > overlap || ez + 1.0e-7 > overlap)
                    {
                        touched.push(state);
                    }
                }
            }
        }
        for state in touched {
            let ctx = Ctx {
                block: Some(state),
                ..Ctx::default()
            };
            self.fire_trigger(i, "slide_down_block", &ctx);
        }
    }

    /// `ServerPlayer.triggerDimensionChangeTriggers`: `nether_travel` on the way back from the
    /// Nether, from where the player entered it.
    pub(super) fn trigger_nether_travel(
        &mut self,
        i: usize,
        from: composter_world::Dimension,
        to: composter_world::Dimension,
        left_at: Position,
    ) {
        use composter_world::Dimension;
        let sync = &mut self.players[i].adv_sync;
        if from == Dimension::Overworld && to == Dimension::Nether {
            sync.nether_entry = Some(left_at);
        }
        if from == Dimension::Nether
            && to == Dimension::Overworld
            && let Some(entry) = sync.nether_entry
        {
            let ctx = Ctx {
                start: Some([entry.x, entry.y, entry.z]),
                ..Ctx::default()
            };
            self.fire_trigger(i, "nether_travel", &ctx);
        }
        if to != Dimension::Nether {
            self.players[i].adv_sync.nether_entry = None;
        }
    }

    /// `ServerPlayer.resetFallDistance`: `fall_from_height` from where the fall began.
    pub(super) fn reset_fall_distance(&mut self, i: usize) {
        let start = self.players[i].adv_sync.fall_start.take();
        if let Some(start) = start
            && self.players[i].health > 0.0
        {
            let ctx = Ctx {
                start: Some([start.x, start.y, start.z]),
                ..Ctx::default()
            };
            self.fire_trigger(i, "fall_from_height", &ctx);
        }
        self.players[i].fall_distance = 0.0;
    }

    /// `ItemUsedOnLocationTrigger`: `tool` is the stack as it was before the use.
    pub(super) fn trigger_item_used_on_block(&mut self, i: usize, pos: BlockPos, tool: Option<ItemStack>) {
        let Some(block) = self.block_at(pos) else {
            return;
        };
        let ctx = Ctx {
            block: Some(block),
            origin: Some([
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ]),
            tool: tool.clone(),
            item: tool,
            ..Ctx::default()
        };
        self.fire_trigger(i, "item_used_on_block", &ctx);
    }

    /// `AnyBlockInteractionTrigger` (`any_block_use`, with the tool) and
    /// `DefaultBlockInteractionTrigger` (`default_block_use`): the block at `pos` consumed a use.
    pub(super) fn trigger_block_use(
        &mut self,
        i: usize,
        pos: BlockPos,
        tool: Option<ItemStack>,
        kind: &str,
    ) {
        let Some(block) = self.block_at(pos) else {
            return;
        };
        let ctx = Ctx {
            block: Some(block),
            origin: Some([f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5]),
            tool,
            ..Ctx::default()
        };
        self.fire_trigger(i, kind, &ctx);
    }

    /// `PlayerHurtEntityTrigger` for an entity the game does not model as a mob: a 1 point hit.
    pub(super) fn trigger_hurt_entity_facts(&mut self, i: usize, victim: EntityFacts) {
        let damage = DamageFacts {
            dealt: 1.0,
            taken: 1.0,
            blocked: false,
            tags: Vec::new(),
            direct: Some(self.player_facts(i)),
            source: Some(self.player_facts(i)),
        };
        let ctx = Ctx {
            entities: vec![("entity", victim)],
            damage: Some(damage),
            ..Ctx::default()
        };
        self.fire_trigger(i, "player_hurt_entity", &ctx);
    }

    /// `PlayerInteractTrigger` for `player_sheared_equipment`: `item` is the sheared-off stack.
    pub(super) fn trigger_sheared_equipment(&mut self, i: usize, target: i32, item: ItemStack) {
        let Some(facts) = self.mob_facts(target) else {
            return;
        };
        let ctx = Ctx {
            item: Some(item),
            entities: vec![("entity", facts)],
            ..Ctx::default()
        };
        self.fire_trigger(i, "player_sheared_equipment", &ctx);
    }

    /// `Mob.shearItem` for the body slot: the armor drops, the shears wear by one and snip.
    pub(super) fn shear_body_equipment(&mut self, i: usize, target: i32, hand: crate::session::Hand) {
        let Some(name) = self.mobs[&target].equipment("body").map(str::to_owned) else {
            return;
        };
        let at = self.mobs[&target].position;
        self.wear_hand_tool(i, hand);
        if let Some(id) = composter_data::items::id(&name) {
            let stack = ItemStack::new(id, 1);
            self.spawn_item_raw(at, stack.clone(), crate::session::Velocity::default(), 10);
            self.world_sound("entity.shears.snip", at, 1.0, 1.0);
            let m = self.mobs.get_mut(&target).expect("checked");
            if let Some(composter_nbt::Tag::Compound(mut eq)) = m.common.extra.get("equipment").cloned() {
                eq.0.remove("body");
                m.common.extra.insert("equipment", composter_nbt::Tag::Compound(eq));
            }
            self.trigger_sheared_equipment(i, target, stack);
        }
    }

    /// `ItemDurabilityTrigger` (`ServerPlayer`s only, see `ItemStack.applyDamage`): `stack` is the
    /// stack before the change, `new_damage` its damage afterwards.
    pub(super) fn trigger_item_durability(&mut self, i: usize, stack: &ItemStack, new_damage: u16) {
        if datapack::trigger_entries("item_durability_changed").is_empty() && !cfg!(test) {
            return;
        }
        let max = i32::from(composter_data::items::max_damage(stack.item));
        let ctx = Ctx {
            item: Some(stack.clone()),
            durability: Some(max - i32::from(new_damage)),
            delta: Some(i32::from(stack.damage) - i32::from(new_damage)),
            ..Ctx::default()
        };
        self.fire_trigger(i, "item_durability_changed", &ctx);
    }

    /// `BeeNestDestroyedTrigger`: a player broke a hive; `bees` is how many were inside.
    pub(super) fn trigger_bee_nest_destroyed(
        &mut self,
        i: usize,
        pos: BlockPos,
        block: BlockState,
        tool: Option<ItemStack>,
        bees: i32,
    ) {
        let ctx = Ctx {
            block: Some(block),
            origin: Some([f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5]),
            item: tool,
            bees: Some(bees),
            ..Ctx::default()
        };
        self.fire_trigger(i, "bee_nest_destroyed", &ctx);
    }

    /// `PlayerInteractedWithEntityTrigger`: `item` is the stack that was in the hand.
    pub(super) fn trigger_interacted_with_entity(&mut self, i: usize, target: i32, item: Option<ItemStack>) {
        let Some(facts) = self.mob_facts(target) else {
            return;
        };
        let ctx = Ctx {
            item,
            entities: vec![("entity", facts)],
            ..Ctx::default()
        };
        self.fire_trigger(i, "player_interacted_with_entity", &ctx);
    }

    /// `Animal.spawnChildFromBreeding`: `bred_animals` for the player who fed the parents.
    pub(super) fn trigger_bred_animals(&mut self, cause: uuid::Uuid, parent: i32, partner: i32, child: i32) {
        let Some(i) = self.player_index(cause) else {
            return;
        };
        let (Some(parent), Some(partner), Some(child)) =
            (self.mob_facts(parent), self.mob_facts(partner), self.mob_facts(child))
        else {
            return;
        };
        let ctx = Ctx {
            entities: vec![("parent", parent), ("partner", partner), ("child", child)],
            ..Ctx::default()
        };
        self.fire_trigger(i, "bred_animals", &ctx);
    }

    /// `Entity.startRiding` of a player: `started_riding`.
    pub(super) fn trigger_started_riding(&mut self, rider: i32) {
        if let Some(i) = self.players.iter().position(|p| p.entity_id == rider) {
            self.fire_trigger(i, "started_riding", &Ctx::default());
        }
    }

    /// `ContainerEntity.unpackChestVehicleLootTable` and `RandomizableContainer.unpackLootTable`:
    /// a player's `player_generates_container_loot`.
    pub(super) fn trigger_generates_container_loot(&mut self, i: usize, table: &str) {
        let ctx = Ctx {
            loot_table: Some(table.to_owned()),
            ..Ctx::default()
        };
        self.fire_trigger(i, "player_generates_container_loot", &ctx);
    }

    /// `BrewingStandMenu`: a player took a potion out of a stand.
    pub(super) fn trigger_brewed_potion(&mut self, i: usize, potion: Option<String>) {
        let ctx = Ctx {
            potion,
            ..Ctx::default()
        };
        self.fire_trigger(i, "brewed_potion", &ctx);
    }

    /// `Raid`: the players that fought off the raid become heroes of the village.
    pub(super) fn trigger_hero_of_the_village(&mut self, i: usize) {
        self.fire_trigger(i, "hero_of_the_village", &Ctx::default());
    }

    /// `LightningBolt.tick` at its end: `lightning_strike` for every player within 256 blocks.
    /// The bystanders are the living entities within 15 blocks that the bolt did not hit.
    pub(super) fn trigger_lightning_strike(&mut self, at: Position, blocks_set_on_fire: i32) {
        let mut bolt = EntityFacts::at("minecraft:lightning_bolt", at, self.dim.key());
        bolt.lightning = Some(LightningFacts {
            blocks_set_on_fire,
            entity_struck: None,
        });
        let hit = |p: Position| {
            (p.x - at.x).abs() < 3.0 && (p.z - at.z).abs() < 3.0 && p.y > at.y - 3.0 && p.y < at.y + 9.0
        };
        let near = |p: Position| {
            (p.x - at.x).abs() <= 15.0 && (p.z - at.z).abs() <= 15.0 && p.y >= at.y - 15.0 && p.y <= at.y + 21.0
        };
        let mut bystanders: Vec<EntityFacts> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.alive() && near(m.position) && !hit(m.position))
            .filter_map(|(&id, _)| self.mob_facts(id))
            .collect();
        let viewers: Vec<usize> = (0..self.players.len())
            .filter(|&i| {
                let p = &self.players[i];
                p.loaded && !p.dead && !p.closing && p.dim.key() == self.dim.key()
            })
            .collect();
        for &i in &viewers {
            if near(self.players[i].position) && !hit(self.players[i].position) {
                bystanders.push(self.player_facts(i));
            }
        }
        for i in viewers {
            let p = self.players[i].position;
            let far = (p.x - at.x).powi(2) + (p.y - at.y).powi(2) + (p.z - at.z).powi(2);
            if far >= 256.0 * 256.0 {
                continue;
            }
            let mut entities = vec![("lightning", bolt.clone())];
            entities.extend(bystanders.iter().cloned().map(|b| ("bystander", b)));
            self.fire_trigger(
                i,
                "lightning_strike",
                &Ctx {
                    entities,
                    ..Ctx::default()
                },
            );
        }
    }
}
