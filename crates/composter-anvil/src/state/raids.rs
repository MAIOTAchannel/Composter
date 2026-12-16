//! `Raids.CODEC` (`data/minecraft/raids.dat`): `raids` (each with its `id`), `next_id` and `tick`.

use composter_nbt::{Compound, Tag};
use composter_world::persist::{RaidRecord, RaidsData};

use super::{uuid_from_tag, uuid_to_tag};

/// A raid without one of the mandatory fields is skipped.
pub(super) fn decode_raids(file: Option<Compound>) -> Option<RaidsData> {
    let data = file.as_ref()?.get("data").and_then(Tag::as_compound)?;
    let int = |c: &Compound, k: &str| match c.get(k) {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    };
    let flag = |c: &Compound, k: &str| match c.get(k) {
        Some(Tag::Byte(v)) => Some(*v != 0),
        _ => None,
    };
    let mut out = RaidsData {
        next_id: int(data, "next_id").unwrap_or(1),
        tick: int(data, "tick").unwrap_or(0),
        raids: Vec::new(),
    };
    if let Some(Tag::List(list)) = data.get("raids") {
        for tag in list {
            let Some(c) = tag.as_compound() else { continue };
            let record = (|| {
                let center = match c.get("center") {
                    Some(Tag::IntArray(a)) if a.len() == 3 => [a[0], a[1], a[2]],
                    _ => return None,
                };
                Some((
                    int(c, "id")?,
                    RaidRecord {
                        started: flag(c, "started")?,
                        active: flag(c, "active")?,
                        ticks_active: match c.get("ticks_active") {
                            Some(Tag::Long(v)) => *v,
                            _ => return None,
                        },
                        raid_omen_level: int(c, "raid_omen_level")?,
                        groups_spawned: int(c, "groups_spawned")?,
                        cooldown_ticks: int(c, "cooldown_ticks")?,
                        post_raid_ticks: int(c, "post_raid_ticks")?,
                        total_health: match c.get("total_health") {
                            Some(Tag::Float(v)) => *v,
                            _ => return None,
                        },
                        group_count: int(c, "group_count")?,
                        status: c.get("status").and_then(Tag::as_str)?.to_owned(),
                        center,
                        heroes: match c.get("heroes_of_the_village") {
                            Some(Tag::List(l)) => l.iter().filter_map(uuid_from_tag).collect(),
                            _ => Vec::new(),
                        },
                    },
                ))
            })();
            if let Some(record) = record {
                out.raids.push(record);
            }
        }
    }
    Some(out)
}

pub(super) fn encode_raids(data: &mut Compound, raids: &RaidsData) {
    let list: Vec<Tag> = raids
        .raids
        .iter()
        .map(|(id, r)| {
            let mut c = Compound::new();
            c.insert("id", *id);
            c.insert("started", Tag::Byte(i8::from(r.started)));
            c.insert("active", Tag::Byte(i8::from(r.active)));
            c.insert("ticks_active", Tag::Long(r.ticks_active));
            c.insert("raid_omen_level", r.raid_omen_level);
            c.insert("groups_spawned", r.groups_spawned);
            c.insert("cooldown_ticks", r.cooldown_ticks);
            c.insert("post_raid_ticks", r.post_raid_ticks);
            c.insert("total_health", Tag::Float(r.total_health));
            c.insert("group_count", r.group_count);
            c.insert("status", Tag::String(r.status.clone()));
            c.insert("center", Tag::IntArray(r.center.to_vec()));
            c.insert(
                "heroes_of_the_village",
                Tag::List(r.heroes.iter().map(|u| uuid_to_tag(*u)).collect()),
            );
            Tag::Compound(c)
        })
        .collect();
    data.insert("raids", Tag::List(list));
    data.insert("next_id", raids.next_id);
    data.insert("tick", raids.tick);
}
