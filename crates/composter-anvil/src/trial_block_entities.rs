//! Anvil NBT of the trial spawner (`TrialSpawnerBlockEntity`) and the vault (`VaultBlockEntity`).
//!
//! Both follow the vanilla codecs: fields with their default value are not written (`optionalFieldOf`),
//! unreadable fields fall back to the default (`lenientOptionalFieldOf`).

use composter_nbt::{Compound, Tag};
use composter_world::{ItemStack, TrialSpawner, Vault};

use crate::item_nbt::LoadReport;
use crate::misc_block_entities::{single_stack, stack_tag};

fn number(tag: Option<&Tag>) -> Option<i64> {
    match tag? {
        Tag::Byte(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Long(v) => Some(*v),
        Tag::Float(v) => Some(*v as i64),
        Tag::Double(v) => Some(*v as i64),
        _ => None,
    }
}

fn float(tag: Option<&Tag>) -> Option<f64> {
    match tag? {
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Double(v) => Some(*v),
        other => number(Some(other)).map(|v| v as f64),
    }
}

/// A set of UUIDs (`UUIDUtil.CODEC_SET`): a list of int arrays.
fn uuids(tag: Option<&Tag>) -> Vec<[i32; 4]> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in list.iter() {
        if let Tag::IntArray(v) = entry
            && let [a, b, c, d] = v.as_slice()
            && !out.contains(&[*a, *b, *c, *d])
        {
            out.push([*a, *b, *c, *d]);
        }
    }
    out
}

fn uuid_list(uuids: &[[i32; 4]]) -> Tag {
    Tag::List(uuids.iter().map(|u| Tag::IntArray(u.to_vec())).collect())
}

/// A resource key (`LootTable.KEY_CODEC`): the identifier with its namespace.
fn key(tag: Option<&Tag>) -> Option<String> {
    match tag? {
        Tag::String(s) if !s.is_empty() => Some(if s.contains(':') {
            s.clone()
        } else {
            format!("minecraft:{s}")
        }),
        _ => None,
    }
}

/// `TrialSpawnerStateData.Packed` and `TrialSpawner.FullConfig`.
pub(crate) fn decode_trial_spawner(entry: &Compound) -> TrialSpawner {
    let defaults = TrialSpawner::default();
    let config = |name: &str| match entry.get(name) {
        Some(tag @ (Tag::String(_) | Tag::Compound(_))) => Some(tag.clone()),
        _ => None,
    };
    TrialSpawner {
        normal_config: config("normal_config"),
        ominous_config: config("ominous_config"),
        target_cooldown_length: number(entry.get("target_cooldown_length"))
            .filter(|v| *v >= 0)
            .map_or(defaults.target_cooldown_length, |v| v.min(i64::from(i32::MAX)) as i32),
        required_player_range: number(entry.get("required_player_range"))
            .filter(|v| (1..=128).contains(v))
            .map_or(defaults.required_player_range, |v| v as i32),
        detected_players: uuids(entry.get("registered_players")),
        current_mobs: uuids(entry.get("current_mobs")),
        cooldown_ends_at: number(entry.get("cooldown_ends_at")).unwrap_or(0),
        next_mob_spawns_at: number(entry.get("next_mob_spawns_at")).unwrap_or(0),
        total_mobs_spawned: number(entry.get("total_mobs_spawned"))
            .filter(|v| *v >= 0)
            .map_or(0, |v| v.min(i64::from(i32::MAX)) as i32),
        spawn_data: match entry.get("spawn_data") {
            Some(Tag::Compound(c)) if matches!(c.get("entity"), Some(Tag::Compound(_))) => {
                Some(c.clone())
            }
            _ => None,
        },
        ejecting_loot_table: key(entry.get("ejecting_loot_table")),
    }
}

pub(crate) fn encode_trial_spawner(spawner: &TrialSpawner, out: &mut Compound) {
    let defaults = TrialSpawner::default();
    for (name, config) in [
        ("normal_config", &spawner.normal_config),
        ("ominous_config", &spawner.ominous_config),
    ] {
        match config {
            Some(tag) => {
                out.insert(name, tag.clone());
            }
            None => {
                out.0.remove(name);
            }
        }
    }
    let mut put_int = |name: &str, value: i32, default: i32| {
        if value == default {
            out.0.remove(name);
        } else {
            out.insert(name, value);
        }
    };
    put_int(
        "target_cooldown_length",
        spawner.target_cooldown_length,
        defaults.target_cooldown_length,
    );
    put_int(
        "required_player_range",
        spawner.required_player_range,
        defaults.required_player_range,
    );
    put_int("total_mobs_spawned", spawner.total_mobs_spawned, 0);
    for (name, value) in [
        ("cooldown_ends_at", spawner.cooldown_ends_at),
        ("next_mob_spawns_at", spawner.next_mob_spawns_at),
    ] {
        if value == 0 {
            out.0.remove(name);
        } else {
            out.insert(name, Tag::Long(value));
        }
    }
    for (name, list) in [
        ("registered_players", &spawner.detected_players),
        ("current_mobs", &spawner.current_mobs),
    ] {
        if list.is_empty() {
            out.0.remove(name);
        } else {
            out.insert(name, uuid_list(list));
        }
    }
    match &spawner.spawn_data {
        Some(data) => {
            out.insert("spawn_data", Tag::Compound(data.clone()));
        }
        None => {
            out.0.remove("spawn_data");
        }
    }
    match &spawner.ejecting_loot_table {
        Some(table) => {
            out.insert("ejecting_loot_table", table.as_str());
        }
        None => {
            out.0.remove("ejecting_loot_table");
        }
    }
}

fn compound<'a>(entry: &'a Compound, name: &str) -> Option<&'a Compound> {
    match entry.get(name) {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    }
}

/// `VaultBlockEntity.loadAdditional`: `config`, `shared_data` and `server_data`.
pub(crate) fn decode_vault(entry: &Compound, report: &mut LoadReport) -> Vault {
    let trial_key = composter_data::items::id("minecraft:trial_key").map(|id| ItemStack::new(id, 1));
    let mut vault = Vault::new(trial_key);
    if let Some(config) = compound(entry, "config") {
        let activation = float(config.get("activation_range")).unwrap_or(Vault::DEFAULT_ACTIVATION_RANGE);
        let deactivation =
            float(config.get("deactivation_range")).unwrap_or(Vault::DEFAULT_DEACTIVATION_RANGE);
        // `VaultConfig.validate`: an invalid config is dropped for the default one.
        if activation <= deactivation {
            vault.activation_range = activation;
            vault.deactivation_range = deactivation;
            if let Some(table) = key(config.get("loot_table")) {
                vault.loot_table = table;
            }
            // `ItemStack.lenientOptionalFieldOf("key_item")`: no key item is an empty one.
            vault.key_item = single_stack(config.get("key_item"), report);
            vault.display_loot_table = key(config.get("override_loot_table_to_display"));
            vault.connected_particles_range = vault.deactivation_range;
        }
    }
    if let Some(shared) = compound(entry, "shared_data") {
        vault.display_item = single_stack(shared.get("display_item"), report);
        vault.connected_players = uuids(shared.get("connected_players"));
        if let Some(range) = float(shared.get("connected_particles_range")) {
            vault.connected_particles_range = range;
        }
    }
    if let Some(server) = compound(entry, "server_data") {
        vault.rewarded_players = uuids(server.get("rewarded_players"));
        vault.state_updating_resumes_at = number(server.get("state_updating_resumes_at")).unwrap_or(0);
        if let Some(Tag::List(items)) = server.get("items_to_eject") {
            for item in items.iter() {
                if let Some(stack) = single_stack(Some(item), report) {
                    vault.items_to_eject.push(stack);
                }
            }
        }
    }
    vault
}

pub(crate) fn encode_vault(vault: &Vault, previous: Option<&Compound>, out: &mut Compound) {
    let prev = |outer: &str, inner: &str| {
        previous
            .and_then(|p| compound(p, outer))
            .and_then(|c| c.get(inner))
    };
    let mut config = Compound::new();
    config.insert("loot_table", vault.loot_table.as_str());
    config.insert("activation_range", Tag::Double(vault.activation_range));
    config.insert("deactivation_range", Tag::Double(vault.deactivation_range));
    if let Some(tag) = vault
        .key_item
        .as_ref()
        .and_then(|k| stack_tag(k, prev("config", "key_item")))
    {
        config.insert("key_item", tag);
    }
    if let Some(table) = &vault.display_loot_table {
        config.insert("override_loot_table_to_display", table.as_str());
    }
    out.insert("config", Tag::Compound(config));
    let mut shared = Compound::new();
    if let Some(tag) = vault
        .display_item
        .as_ref()
        .and_then(|d| stack_tag(d, prev("shared_data", "display_item")))
    {
        shared.insert("display_item", tag);
    }
    if !vault.connected_players.is_empty() {
        shared.insert("connected_players", uuid_list(&vault.connected_players));
    }
    if vault.connected_particles_range != Vault::DEFAULT_DEACTIVATION_RANGE {
        shared.insert("connected_particles_range", Tag::Double(vault.connected_particles_range));
    }
    out.insert("shared_data", Tag::Compound(shared));
    let mut server = Compound::new();
    if !vault.rewarded_players.is_empty() {
        server.insert("rewarded_players", uuid_list(&vault.rewarded_players));
    }
    if vault.state_updating_resumes_at != 0 {
        server.insert("state_updating_resumes_at", Tag::Long(vault.state_updating_resumes_at));
    }
    if !vault.items_to_eject.is_empty() {
        server.insert(
            "items_to_eject",
            Tag::List(
                vault
                    .items_to_eject
                    .iter()
                    .filter_map(|s| stack_tag(s, None))
                    .collect(),
            ),
        );
    }
    if vault.total_ejections_needed != 0 {
        server.insert("total_ejections_needed", vault.total_ejections_needed);
    }
    out.insert("server_data", Tag::Compound(server));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::misc_block_entities::{decode, encode};
    use composter_world::BlockEntity;

    fn at(id: &str) -> Compound {
        Compound::new().with("id", id).with("x", 1).with("y", 2).with("z", 3)
    }

    fn round(id: &str, entity: &BlockEntity) -> BlockEntity {
        let entry = encode(id, (1, 2, 3), entity, None).expect("encodes");
        decode(id, &entry, &mut LoadReport::default()).expect("decodes")
    }

    #[test]
    fn a_trial_spawner_with_fight_state_survives_a_round_trip() {
        let spawner = TrialSpawner {
            normal_config: Some(Tag::String("minecraft:trial_chamber/melee/zombie/normal".into())),
            ominous_config: Some(Tag::Compound(Compound::new().with("spawn_range", 6))),
            target_cooldown_length: 1200,
            required_player_range: 20,
            detected_players: vec![[1, 2, 3, 4], [5, 6, 7, 8]],
            current_mobs: vec![[9, 10, 11, 12]],
            cooldown_ends_at: 5000,
            next_mob_spawns_at: 4200,
            total_mobs_spawned: 3,
            spawn_data: Some(Compound::new().with(
                "entity",
                Tag::Compound(Compound::new().with("id", "minecraft:zombie")),
            )),
            ejecting_loot_table: Some("minecraft:spawners/trial_chamber/key".into()),
        };
        let entity = BlockEntity::TrialSpawner(Box::new(spawner));
        let entry = encode("minecraft:trial_spawner", (1, 2, 3), &entity, None).unwrap();
        assert_eq!(
            entry.get_str("normal_config"),
            Some("minecraft:trial_chamber/melee/zombie/normal")
        );
        assert_eq!(entry.get("cooldown_ends_at"), Some(&Tag::Long(5000)));
        assert!(matches!(entry.get("registered_players"), Some(Tag::List(l)) if l.len() == 2));
        assert_eq!(round("minecraft:trial_spawner", &entity), entity);
    }

    #[test]
    fn a_default_trial_spawner_writes_nothing_but_the_position() {
        let entity = BlockEntity::TrialSpawner(Box::default());
        let entry = encode("minecraft:trial_spawner", (1, 2, 3), &entity, None).unwrap();
        assert_eq!(entry.0.len(), 5, "id, x, y, z and keepPacked only: {entry:?}");
        let Some(BlockEntity::TrialSpawner(plain)) = decode(
            "minecraft:trial_spawner",
            &at("minecraft:trial_spawner"),
            &mut LoadReport::default(),
        ) else {
            panic!("trial spawner");
        };
        assert_eq!(*plain, TrialSpawner::default());
        assert_eq!(plain.target_cooldown_length, 36000);
        assert_eq!(plain.required_player_range, 14);
    }

    #[test]
    fn a_vault_keeps_config_rewards_and_ejection_queue() {
        let key = composter_data::items::id("minecraft:ominous_trial_key").unwrap();
        let diamond = composter_data::items::id("minecraft:diamond").unwrap();
        let mut vault = Vault::new(Some(ItemStack::new(key, 1)));
        vault.loot_table = "minecraft:chests/trial_chambers/reward_ominous".into();
        vault.display_loot_table = Some("minecraft:chests/trial_chambers/reward_ominous_unique".into());
        vault.activation_range = 3.0;
        vault.deactivation_range = 6.0;
        vault.connected_particles_range = 6.0;
        vault.rewarded_players = vec![[1, 1, 1, 1], [2, 2, 2, 2]];
        vault.state_updating_resumes_at = 777;
        vault.items_to_eject = vec![ItemStack::new(diamond, 3)];
        vault.display_item = Some(ItemStack::new(diamond, 3));
        vault.connected_players = vec![[3, 3, 3, 3]];
        let entity = BlockEntity::Vault(Box::new(vault));
        let entry = encode("minecraft:vault", (1, 2, 3), &entity, None).unwrap();
        let Some(Tag::Compound(config)) = entry.get("config") else {
            panic!("config");
        };
        assert_eq!(config.get("activation_range"), Some(&Tag::Double(3.0)));
        assert_eq!(config.get_str("loot_table"), Some("minecraft:chests/trial_chambers/reward_ominous"));
        let Some(Tag::Compound(server)) = entry.get("server_data") else {
            panic!("server_data");
        };
        assert_eq!(server.get("state_updating_resumes_at"), Some(&Tag::Long(777)));
        assert_eq!(round("minecraft:vault", &entity), entity);
    }

    #[test]
    fn a_vault_without_config_uses_the_default_trial_key_and_an_invalid_one_too() {
        let Some(BlockEntity::Vault(plain)) = decode(
            "minecraft:vault",
            &at("minecraft:vault"),
            &mut LoadReport::default(),
        ) else {
            panic!("vault");
        };
        assert_eq!(plain.loot_table, "minecraft:chests/trial_chambers/reward");
        assert_eq!((plain.activation_range, plain.deactivation_range), (4.0, 4.5));
        assert_eq!(
            plain.key_item.as_ref().map(|k| k.item),
            composter_data::items::id("minecraft:trial_key")
        );
        // Activation range above the deactivation range: the config is refused as a whole.
        let mut entry = at("minecraft:vault");
        entry.insert(
            "config",
            Compound::new()
                .with("activation_range", Tag::Double(9.0))
                .with("deactivation_range", Tag::Double(2.0)),
        );
        let Some(BlockEntity::Vault(bad)) =
            decode("minecraft:vault", &entry, &mut LoadReport::default())
        else {
            panic!("vault");
        };
        assert_eq!(bad.activation_range, 4.0);
    }
}
