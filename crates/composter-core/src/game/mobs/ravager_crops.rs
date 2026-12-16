//! CropBlock and PitcherCropBlock entityInside. Unlike horizontal leaf
//! collisions, this includes standing still, NoAI and movement through crops.
use super::Bx;
use crate::game::{
    Game,
    sculk::{GameEvent, Source, sensors::block_centre},
};
use composter_world::{BlockPos, gamerules::Rule};

fn is_crop(name: &str) -> bool {
    // Not the #crops tag: stems are not CropBlock subclasses.
    matches!(
        name,
        "minecraft:wheat"
            | "minecraft:carrots"
            | "minecraft:potatoes"
            | "minecraft:beetroots"
            | "minecraft:torchflower_crop"
            | "minecraft:pitcher_crop"
    )
}

impl Game {
    pub(super) fn ravager_crops(&mut self, id: i32, body: Bx, moved: [f64; 3], z_first: bool) {
        if !self.rule(Rule::MobGriefing) {
            return;
        }
        let uuid = self.mobs[&id].uuid;
        let mut visited = std::collections::HashSet::new();
        let mut visit = |pos| {
            let Some(state) = self.state_at(pos) else {
                return;
            };
            if !composter_data::blocks::name(state).is_some_and(is_crop)
                || !visited.insert(pos)
                || !self
                    .mobs
                    .get(&id)
                    .is_some_and(|m| m.uuid == uuid && m.alive())
                || !self.rule(Rule::MobGriefing)
                || !self.entity_change_block_allowed(id, pos, self.after_removal(state))
                || !self
                    .mobs
                    .get(&id)
                    .is_some_and(|m| m.uuid == uuid && m.alive())
                || self.state_at(pos) != Some(state)
            {
                return;
            }
            if self.destroy_block_dropping(pos) {
                self.game_event(
                    GameEvent::BlockDestroy,
                    block_centre(pos),
                    Source::entity(uuid),
                );
            }
        };
        visit_travel(body, moved, z_first, &mut visit);
    }
}

// Entity.checkInsideBlocks checks Y, then the larger requested horizontal
// component first. Within an axis only the leading face can enter new cells.
// Share the vanilla 16-iteration budget across axes, always checking the end
// box. Never visit the empty diagonal corners of a broad swept AABB.
fn visit_travel(body: Bx, moved: [f64; 3], z_first: bool, visit: &mut impl FnMut(BlockPos)) {
    let eps = -f64::from(1.0e-5_f32);
    let start = body.inflate(eps, eps, eps);
    let mut bounds = start;
    let mut budget = 16;
    let axes = if z_first { [1, 2, 0] } else { [1, 0, 2] };
    for axis in axes {
        if moved[axis] == 0.0 {
            continue;
        }
        let mut delta = [0.0; 3];
        delta[axis] = moved[axis];
        let next = bounds.translate(delta);
        let mut lo = bounds.min.map(|v| v.floor() as i32);
        let mut hi = bounds.max.map(|v| v.floor() as i32);
        let forward = moved[axis] > 0.0;
        let first = if forward { hi[axis] } else { lo[axis] };
        let last = if forward {
            next.max[axis]
        } else {
            next.min[axis]
        }
        .floor() as i32;
        let order = if axis == 2 { [1, 2, 0] } else { [1, 0, 2] };
        visit_cells(
            lo,
            hi,
            order,
            if forward { None } else { Some(axis) },
            visit,
        );
        budget -= 1;
        let mut face = first;
        while face != last && budget > 0 {
            face += if forward { 1 } else { -1 };
            lo[axis] = face;
            hi[axis] = face;
            visit_cells(lo, hi, order, None, visit);
            budget -= 1;
        }
        if budget == 0 {
            break;
        }
        bounds = next;
    }
    if budget == 16 || budget == 0 {
        let end = start.translate(moved);
        visit_cells(
            end.min.map(|v| v.floor() as i32),
            end.max.map(|v| v.floor() as i32),
            [0, 1, 2],
            None,
            visit,
        );
    }
}

fn visit_cells(
    lo: [i32; 3],
    hi: [i32; 3],
    [a, b, c]: [usize; 3],
    reverse: Option<usize>,
    visit: &mut impl FnMut(BlockPos),
) {
    let value = |i, v| {
        if reverse == Some(i) {
            hi[i] - (v - lo[i])
        } else {
            v
        }
    };
    let mut coord = [0; 3];
    for k in lo[c]..=hi[c] {
        coord[c] = value(c, k);
        for j in lo[b]..=hi[b] {
            coord[b] = value(b, j);
            for i in lo[a]..=hi[a] {
                coord[a] = value(a, i);
                visit(BlockPos::new(coord[0], coord[1], coord[2]));
            }
        }
    }
}
