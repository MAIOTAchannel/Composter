//! Native moving piston block states and the five custom fields shared by
//! PistonMovingBlockEntity.saveAdditional and its initial Java chunk update tag.
use crate::blocks;
use composter_nbt::{Compound, Tag};
use composter_world::{BlockState, Face, PistonMotion};

pub fn placeholder(motion: &PistonMotion) -> BlockState {
    let sticky = motion.source
        && (blocks::name(motion.state) == Some("minecraft:sticky_piston")
            || blocks::properties(motion.state).any(|p| p == ("type", "sticky")));
    blocks::state_from_properties(
        "minecraft:moving_piston",
        &[
            ("facing", direction(motion.facing).1),
            ("type", if sticky { "sticky" } else { "normal" }),
        ],
    )
    .unwrap()
}
fn direction(f: Face) -> (i8, &'static str) {
    match f {
        Face::Down => (0, "down"),
        Face::Up => (1, "up"),
        Face::North => (2, "north"),
        Face::South => (3, "south"),
        Face::West => (4, "west"),
        Face::East => (5, "east"),
    }
}

pub fn update_tag(motion: &PistonMotion) -> Compound {
    Compound::new()
        .with("blockState", block_state_tag(motion.state))
        .with("facing", direction(motion.facing).0)
        .with("extending", motion.extending)
        .with("source", motion.source)
        .with("progress", f32::from(motion.step) * 0.5)
}

/// BlockState.CODEC stores default states as a bare registry name.
pub fn block_state_tag(state: BlockState) -> Tag {
    let Some(name) = blocks::name(state) else {
        return Tag::string("minecraft:air");
    };
    if blocks::default_state(name) == Some(state) {
        return Tag::string(name);
    }
    let mut props = Compound::new();
    for (k, v) in blocks::properties(state) {
        props.insert(k, v);
    }
    Tag::Compound(Compound::new().with("id", name).with("properties", props))
}
