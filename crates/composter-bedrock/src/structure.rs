//! Translation between the Bedrock structure editor and the shared template store.
//! Bedrock anchors a transformed volume at its minimum; Java anchors the template origin.
use composter_bedrock_protocol::packets::StructureBlockUpdate;
use composter_core::session::{StructureAction, StructureBlockEdit};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockMirror, BlockPos, BlockRotation, StructureBlock, StructureMode};

/// Relative minimum of a mirrored, then rotated, rectangle about its origin.
fn min_corner(size: [i32; 3], mirror: BlockMirror, rotation: BlockRotation) -> [i32; 2] {
    let mut x = size[0].max(1) - 1;
    let mut z = size[2].max(1) - 1;
    match mirror {
        BlockMirror::FrontBack => x = -x,
        BlockMirror::LeftRight => z = -z,
        BlockMirror::None => {}
    }
    for _ in 0..rotation.ordinal() {
        (x, z) = (-z, x);
    }
    [x.min(0), z.min(0)]
}

/// The editor ID is not an authority. The core checks the real session, game
/// mode, reach and block before changing a template or generating a file.
pub(crate) fn edit(u: StructureBlockUpdate) -> Option<StructureBlockEdit> {
    let mode = match u.mode {
        0 => StructureMode::Data,
        1 => StructureMode::Save,
        2 => StructureMode::Load,
        3 => StructureMode::Corner,
        _ => return None,
    };
    let action = match (u.trigger, mode, u.redstone_save_mode) {
        (false, _, 0 | 1) => StructureAction::UpdateData,
        (true, StructureMode::Save, 0) => StructureAction::SaveToMemory,
        (true, StructureMode::Save, 1) => StructureAction::SaveArea,
        (true, StructureMode::Load, 0 | 1) => StructureAction::LoadArea,
        _ => return None,
    };
    let size = [u.settings.size.x, u.settings.size.y, u.settings.size.z];
    let mut offset = [
        u.settings.offset.x,
        u.settings.offset.y,
        u.settings.offset.z,
    ];
    let valid_offset = |v: &[i32; 3]| v.iter().all(|n| (-48..=48).contains(n));
    if !size.iter().all(|n| (0..=48).contains(n))
        || !valid_offset(&offset)
        || (u.trigger && mode == StructureMode::Save && size.contains(&0))
        || !(0.0..=1.0).contains(&u.settings.integrity)
        || ![
            u.settings.pivot.x,
            u.settings.pivot.y,
            u.settings.pivot.z,
            u.settings.animation_duration,
        ]
        .into_iter()
        .all(f32::is_finite)
        || u.settings.rotation > 3
        || u.settings.animation != 0
        || u.settings.ignore_blocks
        || u.include_players
        || u.keep_structure_void
        || u.waterlogged
        || u.settings.allow_non_ticking
        || !matches!(u.settings.palette.as_str(), "" | "default")
        || (!u.name.is_empty() && !valid_name(&u.name))
        || (u.trigger && u.name.is_empty())
    {
        return None;
    }
    // Reflecting both axes is a half-turn. Carry it into the rotation
    // instead of dropping the second reflection.
    let mut rotation = i32::from(u.settings.rotation);
    let mirror = match u.settings.mirror {
        0 => BlockMirror::None,
        1 => BlockMirror::FrontBack,
        2 => BlockMirror::LeftRight,
        3 => {
            rotation += 2;
            BlockMirror::None
        }
        _ => return None,
    };
    let rotation = BlockRotation::from_ordinal(rotation);
    if mode == StructureMode::Load {
        let [x, z] = min_corner(size, mirror, rotation);
        offset[0] -= x;
        offset[2] -= z;
        if !valid_offset(&offset) {
            return None;
        }
    }
    Some(StructureBlockEdit {
        pos: BlockPos::new(u.position.x, u.position.y, u.position.z),
        action,
        mode,
        name: u.name,
        offset,
        size,
        mirror,
        rotation,
        metadata: u.metadata,
        integrity: u.settings.integrity,
        seed: i64::from(u.settings.seed),
        ignore_entities: u.settings.ignore_entities,
        show_air: false,
        show_bounding_box: u.show_bounds,
        strict: false,
    })
}

pub(crate) fn valid_name(s: &str) -> bool {
    let (ns, path) = s.split_once(':').unwrap_or(("minecraft", s));
    let part = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
    };
    part(ns) && path.split('/').all(part)
}

/// A query needs only a bounding box. For an actual export encode the
/// Bedrock v1 X-major palette layers. Never pass through a Java block-entity
/// compound or silently swap an unmapped state for a placeholder.
pub(crate) fn template_data(s: &composter_core::session::StructureSnapshot) -> Option<Compound> {
    use composter_bedrock_protocol::blocks::{carried_block, java_state_has_water};
    let list = |v: [i32; 3]| Tag::List(v.into_iter().map(Tag::Int).collect());
    let mut root = Compound::new()
        .with("structure_world_origin", list(s.origin))
        .with("size", list(s.size));
    let mut data = Compound::new().with("entities", Tag::List(Vec::new()));
    if let Some(blocks) = &s.blocks {
        let [sx, sy, sz] = s.size;
        if !s.size.iter().all(|n| (1..=48).contains(n)) {
            return None;
        }
        let volume = usize::try_from(sx * sy * sz).ok()?;
        if volume > 32768 {
            return None;
        }
        let mut index = std::collections::HashMap::new();
        let mut palette = Vec::new();
        let mut entry = |state: u32| -> Option<i32> {
            if let Some(i) = index.get(&state) {
                return Some(*i);
            }
            if palette.len() >= 4096 {
                return None;
            }
            let id = palette.len() as i32;
            let block = carried_block(state)?;
            block.get_str("name")?;
            palette.push(Tag::Compound(block));
            index.insert(state, id);
            Some(id)
        };
        let mut positions = Compound::new();
        let mut primary = vec![-1; volume];
        let mut liquid = vec![-1; volume];
        for &([x, y, z], state) in blocks {
            if !(0..sx).contains(&x) || !(0..sy).contains(&y) || !(0..sz).contains(&z) {
                return None;
            }
            let i = ((x * sy + y) * sz + z) as usize;
            if primary[i] != -1 {
                return None;
            }
            primary[i] = entry(state.0)?;
            if let Some(actor) = s.actors.get(&[x, y, z]) {
                // Both pinned BDS packs: bastion/mobs/crossbow_piglin.mcstructure
                // stores a decimal layer index and absolute actor coordinates.
                let pos = BlockPos::new(
                    s.origin[0].checked_add(x)?,
                    s.origin[1].checked_add(y)?,
                    s.origin[2].checked_add(z)?,
                );
                let tag = match actor {
                    composter_world::BlockEntity::Sign(_) | composter_world::BlockEntity::Bell => {
                        crate::block_entities::actor_tag(pos, state, actor)?
                    }
                    composter_world::BlockEntity::Jigsaw(block)
                        if composter_data::blocks::block_entity_type(state) == Some("minecraft:jigsaw") =>
                    {
                        crate::block_entities::jigsaw_export(pos, block)?
                    }
                    _ => return None,
                };
                for key in ["FrontText", "BackText"] {
                    if let Some(side) = tag.get(key)
                        && side.as_compound()?.get_str("Text")?.len() > 1024
                    {
                        return None;
                    }
                }
                positions.insert(i.to_string(), Compound::new().with("block_entity_data", tag));
            }
            if java_state_has_water(state.0) {
                liquid[i] = entry(composter_data::blocks::default_state("minecraft:water")?.0)?;
            }
        }
        if positions.0.len() != s.actors.len() {
            return None;
        }
        let default = Compound::new()
            .with("block_palette", Tag::List(palette))
            .with("block_position_data", positions);
        data.insert("palette", Compound::new().with("default", default));
        // Every vanilla .mcstructure in the 1.26.60.6 and 1.26.70.3
        // distributions uses version 1 with two TAG_List<TAG_Int> layers.
        // An NBT int array is a different tag, even if the numbers match.
        let layer = |ids: Vec<i32>| Tag::List(ids.into_iter().map(Tag::Int).collect());
        data.insert("block_indices", Tag::List(vec![layer(primary), layer(liquid)]));
        root.insert("format_version", 1);
    } else {
        data.insert("palette", Compound::new());
        data.insert(
            "block_indices",
            Tag::List(vec![Tag::List(vec![]), Tag::List(vec![])]),
        );
        root.insert("format_version", 1);
    }
    Some(root.with("structure", data))
}

pub(crate) fn actor_data(actor: Compound, s: &StructureBlock) -> Compound {
    let [dx, dz] = if s.mode == StructureMode::Load {
        min_corner(s.size, s.mirror, s.rotation)
    } else {
        [0, 0]
    };
    // Actor data values are not the packet's StructureBlockType ordinals.
    let mode = match s.mode {
        StructureMode::Save => 1,
        StructureMode::Load => 2,
        StructureMode::Corner => 3,
        StructureMode::Data => 4,
    };
    let mirror = match s.mirror {
        BlockMirror::None => 0,
        BlockMirror::FrontBack => 1,
        BlockMirror::LeftRight => 2,
    };
    actor
        .with("structureName", s.name.as_str())
        .with("data", mode)
        .with("dataField", s.metadata.as_str())
        .with("mirror", Tag::Byte(mirror))
        .with("rotation", Tag::Byte(s.rotation.ordinal() as i8))
        .with("ignoreEntities", Tag::Byte(s.ignore_entities as i8))
        .with("isPowered", Tag::Byte(s.powered as i8))
        .with("showBoundingBox", Tag::Byte(s.show_bounding_box as i8))
        .with("integrity", Tag::Float(s.integrity()))
        .with("seed", Tag::Long(s.seed))
        .with("xStructureOffset", s.offset[0].saturating_add(dx))
        .with("yStructureOffset", s.offset[1])
        .with("zStructureOffset", s.offset[2].saturating_add(dz))
        .with("xStructureSize", s.size[0])
        .with("yStructureSize", s.size[1])
        .with("zStructureSize", s.size[2])
}
