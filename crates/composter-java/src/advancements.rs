//! Java advancement packets: `update_advancements` built from the data pack
//! (`composter_data::datapack`) and the progress the core reports, and `select_advancements_tab`.

use composter_core::session::AdvancementNode;
use composter_data::datapack;
use composter_java_protocol::codec::Identifier;
use composter_java_protocol::generated::registries;
use composter_java_protocol::packets::play::clientbound::{
    AdvancementDisplay, PositionedAdvancement, SelectAdvancementsTab, UpdateAdvancements,
};
use composter_java_protocol::packets::play::ItemStack;
use composter_nbt::{Compound, Tag};
use serde_json::Value;

use crate::conn::{Conn, ConnError};

fn id_of(id: &str) -> Identifier {
    Identifier::new_unchecked(if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    })
}

/// A data pack text component as the network NBT form (`{translate: "..."}`, or a plain string).
fn component_tag(value: &Value) -> Tag {
    match value {
        Value::String(text) => Tag::String(text.clone()),
        Value::Object(map) => {
            let mut c = Compound::new();
            for (key, v) in map {
                if let Some(text) = v.as_str() {
                    c.insert(key.as_str(), text);
                }
            }
            Tag::Compound(c)
        }
        _ => Tag::String(String::new()),
    }
}

/// The icon (`ItemStackTemplate`): the item, its count, and the components the client draws.
fn icon_of(icon: &Value) -> ItemStack {
    let item = icon["id"]
        .as_str()
        .and_then(composter_data::items::id)
        .map_or(0, |id| id as i32);
    let count = icon["count"].as_i64().map_or(1, |c| c.clamp(1, 99) as i32);
    let mut stack = ItemStack::new(item, count);
    let components = &icon["components"];
    if let Some(layers) = components["minecraft:banner_patterns"].as_array() {
        stack.banner_patterns = layers
            .iter()
            .filter_map(|layer| {
                let pattern = registries::entry_id("minecraft:banner_pattern", layer["pattern"].as_str()?)?;
                let color = composter_world::DYE_NAMES
                    .iter()
                    .position(|n| Some(*n) == layer["color"].as_str())?;
                Some((pattern, color as i32))
            })
            .collect();
    }
    if let Some(sherds) = components["minecraft:pot_decorations"].as_object() {
        let sherd = |face: &str| {
            sherds
                .get(face)
                .and_then(|s| s["id"].as_str())
                .and_then(composter_data::items::id)
                .map(|id| id as i32)
        };
        stack.pot_decorations = Some([sherd("back"), sherd("left"), sherd("right"), sherd("front")]);
    }
    stack
}

fn display_of(display: &Value) -> AdvancementDisplay {
    AdvancementDisplay {
        title: component_tag(&display["title"]),
        description: component_tag(&display["description"]),
        icon: icon_of(&display["icon"]),
        frame: match display["frame"].as_str() {
            Some("challenge") => 1,
            Some("goal") => 2,
            _ => 0,
        },
        background: display["background"].as_str().map(id_of),
        show_toast: display["show_toast"].as_bool().unwrap_or(true),
        hidden: display["hidden"].as_bool().unwrap_or(false),
    }
}

/// `PositionedAdvancement.fromNode`.
fn positioned(node: &AdvancementNode) -> Option<PositionedAdvancement> {
    let advancement = datapack::advancement(&node.id)?;
    let requirements: Vec<Vec<String>> = match advancement["requirements"].as_array() {
        Some(groups) => groups
            .iter()
            .map(|group| {
                group
                    .as_array()
                    .map(|names| names.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default()
            })
            .collect(),
        None => advancement["criteria"]
            .as_object()
            .map(|c| c.keys().map(|k| vec![k.clone()]).collect())
            .unwrap_or_default(),
    };
    Some(PositionedAdvancement {
        id: id_of(&node.id),
        parent: advancement["parent"].as_str().map(id_of),
        display: advancement["display"]
            .is_object()
            .then(|| display_of(&advancement["display"])),
        requirements,
        sends_telemetry_event: advancement["sends_telemetry_event"].as_bool().unwrap_or(false),
        x: node.x,
        y: node.y,
    })
}

#[allow(clippy::type_complexity)]
pub(crate) fn queue_update(
    conn: &mut Conn,
    reset: bool,
    added: &[AdvancementNode],
    removed: &[String],
    progress: &[(String, Vec<(String, Option<i64>)>)],
) -> Result<(), ConnError> {
    conn.queue(&UpdateAdvancements {
        reset,
        added: added.iter().filter_map(positioned).collect(),
        removed: removed.iter().map(|id| id_of(id)).collect(),
        progress: progress
            .iter()
            .map(|(id, criteria)| (id_of(id), criteria.clone()))
            .collect(),
        show_advancements: true,
    })
}

pub(crate) fn queue_select_tab(conn: &mut Conn, tab: Option<&str>) -> Result<(), ConnError> {
    conn.queue(&SelectAdvancementsTab {
        tab: tab.map(id_of),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str) -> AdvancementNode {
        AdvancementNode {
            id: id.to_owned(),
            x: 1.0,
            y: 2.0,
        }
    }

    #[test]
    fn displayed_advancements_carry_their_display_data() {
        let root = positioned(&node("story/root")).unwrap();
        assert_eq!(root.id.as_str(), "minecraft:story/root");
        assert_eq!(root.parent, None);
        let display = root.display.unwrap();
        assert_eq!(display.frame, 0);
        assert!(!display.show_toast);
        assert_eq!(
            display.background.as_ref().map(Identifier::as_str),
            Some("minecraft:gui/advancements/backgrounds/stone")
        );
        assert_eq!(
            display.icon.item,
            composter_data::items::id("minecraft:grass_block").unwrap() as i32
        );
        assert_eq!(root.requirements, [["crafting_table"]]);
        let diamonds = positioned(&node("story/shiny_gear")).unwrap();
        assert_eq!(diamonds.parent.unwrap().as_str(), "minecraft:story/mine_diamond");
        let challenge = positioned(&node("adventure/kill_all_mobs")).unwrap();
        assert_eq!(challenge.display.unwrap().frame, 1);
        // Recipe advancements are sent without a display.
        let recipe = positioned(&node("recipes/misc/charcoal")).unwrap();
        assert!(recipe.display.is_none());
    }

    #[test]
    fn icons_with_components_keep_what_the_client_draws() {
        let banner = positioned(&node("adventure/voluntary_exile")).unwrap();
        let icon = banner.display.unwrap().icon;
        assert_eq!(icon.banner_patterns.len(), 8);
        let pot = positioned(&node("adventure/craft_decorated_pot_using_only_sherds")).unwrap();
        let sherds = pot.display.unwrap().icon.pot_decorations.unwrap();
        assert!(sherds[3].is_some() && sherds[1].is_some() && sherds[0].is_none());
    }

    #[test]
    fn every_data_pack_advancement_encodes() {
        use composter_java_protocol::codec::{Decode, Encode};
        let nodes: Vec<_> = datapack::advancements().keys().map(|id| node(id)).collect();
        let packet = UpdateAdvancements {
            reset: true,
            added: nodes.iter().filter_map(positioned).collect(),
            removed: Vec::new(),
            progress: Vec::new(),
            show_advancements: true,
        };
        assert_eq!(packet.added.len(), nodes.len());
        let bytes = packet.encode_to_vec().unwrap();
        assert_eq!(UpdateAdvancements::decode_exact(&bytes).unwrap(), packet);
    }
}
