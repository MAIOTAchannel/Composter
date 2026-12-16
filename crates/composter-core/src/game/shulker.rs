use std::sync::Arc;

use composter_data::{blocks, items};
use composter_world::{BlockEntity, BlockPos, BlockState, Face, ItemMeta, ItemStack};

use super::Game;
use super::phys::Bx;
use crate::session::GameMode;

pub(super) const BLOCK_ENTITY: &str = "minecraft:shulker_box";

impl Game {
    pub(super) fn opaque_shulker_at(&self, pos: BlockPos) -> bool {
        self.block_at(pos).and_then(blocks::block_entity_type) == Some(BLOCK_ENTITY)
            && self
                .chunks
                .get(pos.chunk())
                .and_then(|chunk| chunk.block_entity(pos))
                == Some(&BlockEntity::Opaque)
    }

    pub(super) fn shulker_lid_clear(&self, pos: BlockPos, facing: Face) -> bool {
        if self.containers.by_pos.get(&pos).is_some_and(|id| {
            self.players
                .iter()
                .any(|p| p.open_container_id() == Some(*id))
        }) {
            return true;
        }
        let next = facing.offset(pos);
        let here = [pos.x, pos.y, pos.z];
        let adjacent = [next.x, next.y, next.z];
        let min = std::array::from_fn(|axis| {
            f64::from(here[axis])
                + if adjacent[axis] < here[axis] {
                    -0.5
                } else if adjacent[axis] > here[axis] {
                    1.0
                } else {
                    0.0
                }
        });
        let max = std::array::from_fn(|axis| {
            f64::from(here[axis])
                + if adjacent[axis] < here[axis] {
                    0.0
                } else if adjacent[axis] > here[axis] {
                    1.5
                } else {
                    1.0
                }
        });
        let region = Bx { min, max }.inflate(-1.0e-6, -1.0e-6, -1.0e-6);
        let mut blocks = Vec::new();
        self.gather_collision(&region, None, &mut blocks);
        !blocks.iter().any(|block| region.intersects(block))
            && !self.players.iter().any(|player| {
                player.here && !player.dead
                    && player.game_mode != GameMode::Spectator
                    && region.intersects(&Bx::around(
                        player.position,
                        0.6,
                        if player.sneaking { 1.5 } else { 1.8 },
                    ))
            })
    }

    pub(super) fn shulker_item(&self, pos: BlockPos, state: BlockState) -> Option<ItemStack> {
        if blocks::block_entity_type(state) != Some(BLOCK_ENTITY) {
            return None;
        }
        let mut stack = ItemStack::new(items::id(blocks::name(state)?)?, 1);
        if let Some((slots, name)) = self.chunks.container(pos) {
            let container = slots.iter().any(Option::is_some).then(|| Arc::from(slots));
            if container.is_some() || name.is_some() {
                stack.meta = Some(Arc::new(ItemMeta {
                    custom_name: name.map(str::to_owned),
                    container,
                    ..ItemMeta::default()
                }));
            }
        }
        Some(stack)
    }

    pub(super) fn place_shulker_contents(&mut self, pos: BlockPos, stack: &ItemStack) {
        let Some(slots) = stack
            .meta
            .as_ref()
            .and_then(|meta| meta.container.as_deref())
        else {
            return;
        };
        if !items::is_shulker_box(stack.item)
            || self.block_at(pos).and_then(blocks::block_entity_type) != Some(BLOCK_ENTITY)
        {
            return;
        }
        if let Some((items, _)) = self.chunks.container_mut(pos) {
            for (to, from) in items.iter_mut().zip(slots) {
                *to = from.clone();
            }
        }
        self.notify_circuits(pos);
        self.settle_circuits();
    }
}

pub(super) fn has_unsupported_contents(stack: &ItemStack) -> bool {
    items::is_shulker_box(stack.item)
        && stack.meta.as_ref().is_some_and(|meta| {
            meta.container.is_none()
                && meta
                    .disk_components
                    .as_ref()
                    .is_some_and(|raw| raw.has_nonempty_container())
        })
}
