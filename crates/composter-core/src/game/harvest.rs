//! Harvesting berries by hand: a sweet berry bush of age 2 or 3 (`SweetBerryBushBlock.useWithoutItem`)
//! and glow berries on cave vines (`CaveVines.use`).
//!
//! The loot comes from `harvest/sweet_berry_bush` and `harvest/cave_vine` (the block state is
//! the loot context, so the age picks the amount); the stacks pop out of the block, the block
//! goes back to age 1 (no berries) and plays its pick sound with a pitch between 0.8 and 1.2.
//! The extension sees the stacks first (`PlayerHarvestBlockEvent`) and may change or cancel.

use composter_data::{blocks, items};
use composter_world::{BlockPos, BlockState};

use super::Game;
use crate::session::{Hand, ItemStack};

impl Game {
    /// The click of player `i` on a berry block. True when the click was consumed (the berries
    /// were picked, or a plugin cancelled the harvest).
    pub(super) fn use_berries(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
        item: Option<u32>,
    ) -> bool {
        let Some(name) = blocks::name(state) else {
            return false;
        };
        let props: Vec<(&'static str, &'static str)> = blocks::properties(state).collect();
        let get = |key: &str| props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let (table, sound, changed): (&str, &str, (&str, &str)) = match name {
            "minecraft:sweet_berry_bush" => {
                let age: u8 = get("age").and_then(|a| a.parse().ok()).unwrap_or(0);
                // `useItemOn`: bone meal on a bush that can still grow is the item's business.
                if age <= 1 || (age != 3 && item.and_then(items::name) == Some("minecraft:bone_meal")) {
                    return false;
                }
                (
                    "harvest/sweet_berry_bush",
                    "block.sweet_berry_bush.pick_berries",
                    ("age", "1"),
                )
            }
            "minecraft:cave_vines" | "minecraft:cave_vines_plant" => {
                if get("berries") != Some("true") {
                    return false;
                }
                ("harvest/cave_vine", "block.cave_vines.pick_berries", ("berries", "false"))
            }
            _ => return false,
        };
        let mut next: Vec<(&str, &str)> = props.iter().copied().filter(|(k, _)| *k != changed.0).collect();
        next.push(changed);
        let Some(after) = blocks::state_from_properties(name, &next) else {
            return false;
        };
        let ctx = composter_data::loot_json::JsonContext {
            origin: Some([
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ]),
            block: Some(composter_data::loot_json::BlockInfo {
                name: name.to_owned(),
                properties: props.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
            }),
            luck: self.player_attribute_value(i, "luck").unwrap_or(0.0) as f32,
            ..Default::default()
        };
        let rolled = {
            let mut world = super::loot_items::ChunkWorld::new(
                &self.chunks,
                &mut self.maps,
                &*self.generator,
                self.dim,
            );
            composter_data::loot_json::roll_table(table, &ctx, &mut world, &mut self.rng)
        }
        .unwrap_or_default();
        let mut stacks: Vec<Option<ItemStack>> = rolled
            .iter()
            .filter_map(|s| {
                let item = items::id(&s.name)?;
                Some(Some(ItemStack::new(item, s.count.clamp(1, 64) as u8)))
            })
            .collect();
        let player = self.players[i].profile.uuid.to_string();
        let mut nums = vec![
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            if hand == Hand::Main { 0.0 } else { 1.0 },
        ];
        if self.occur_stacks("player_harvest_block", vec![player], &mut nums, &mut stacks) {
            return true;
        }
        if self.block_at(pos) != Some(state) {
            // A plugin changed the block meanwhile.
            return true;
        }
        for stack in stacks.into_iter().flatten() {
            self.spawn_block_drop(pos, stack);
        }
        let pitch = 0.8 + self.rng.next_f32() * 0.4;
        self.block_sound(pos, sound, 1.0, pitch, None);
        self.apply_block_changes(&[(pos, after)], super::blocks::ContainerFate::Discard);
        true
    }
}
