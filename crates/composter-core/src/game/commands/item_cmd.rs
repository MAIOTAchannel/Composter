//! `/item replace|fill|override|modify` on the inventories of players and on block containers.

use composter_data::loot_json::{self, JsonContext};
use composter_world::BlockPos;

use super::effect::display_name;
use super::selector::Ent;
use super::{CommandSource, Game};
use crate::game::loot_items::{ChunkWorld, from_loot, player_info, tag_to_json, to_loot};
use crate::session::{ItemStack, Slot};

const INCOMPLETE: &str = "Unknown or incomplete command, see below for error";
const INCORRECT: &str = "Incorrect argument for command";

/// Where `/item` reads or writes.
enum Place {
    Players(Vec<usize>),
    Block(BlockPos),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Replace,
    Fill,
    Override,
}

pub(super) fn item_label(stack: &ItemStack) -> String {
    let name = composter_data::items::name(stack.item).unwrap_or("air");
    let path = name.strip_prefix("minecraft:").unwrap_or(name);
    let label = match path.strip_suffix("_block") {
        Some("lapis") => "Block of Lapis Lazuli".to_owned(),
        Some(material @ ("amethyst" | "bamboo" | "coal" | "copper" | "diamond" | "emerald"
            | "gold" | "iron" | "netherite" | "quartz" | "raw_copper" | "raw_gold"
            | "raw_iron" | "redstone" | "resin" | "stripped_bamboo")) => {
            format!("Block of {}", display_name(material))
        }
        _ => display_name(path),
    };
    format!("[{label}]")
}

/// The item modifier of the command line: inline SNBT (`{type:"minecraft:set_count",count:3}` or a
/// list of those). Named modifiers would come from data packs, which this server does not load.
fn modifier_argument(words: &[&str]) -> Result<serde_json::Value, String> {
    let text = words.join(" ");
    match text.chars().next() {
        None => Err(INCOMPLETE.to_owned()),
        Some('{' | '[') => super::nbt::parse_snbt(&text).map(|tag| tag_to_json(&tag)),
        Some(_) if words.len() == 1 => Err(format!("Unknown item modifier: {text}")),
        Some(_) => Err(INCORRECT.to_owned()),
    }
}

/// The slot numbers a slot name or wildcard stands for in a player inventory (`0..=40`) or a
/// container of `size` slots.
pub(super) fn slot_set(name: &str, container: Option<usize>) -> Option<Vec<u8>> {
    if let Some(size) = container {
        if name == "container.*" {
            return Some((0..size as u8).collect());
        }
        let index = name.strip_prefix("container.")?.parse::<usize>().ok()?;
        return (index < size).then(|| vec![index as u8]);
    }
    match name {
        "hotbar.*" => Some((0..9).collect()),
        "inventory.*" => Some((9..36).collect()),
        "container.*" => Some((0..36).collect()),
        "armor.*" => Some((36..40).collect()),
        "weapon.*" => Some(vec![0, 40]),
        other => super::misc::slot_for(other).map(|slot| vec![slot]),
    }
}

impl Game {
    pub(in crate::game) fn cmd_item(&mut self, source: CommandSource, rest: &str) {
        match self.item_command(source, rest) {
            Ok((text, count)) => {
                self.reply_success(source, text, true);
                self.finish(count, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn item_place<'a>(
        &mut self,
        source: CommandSource,
        words: &'a [&'a str],
    ) -> Result<(Place, &'a [&'a str], String), String> {
        match words {
            ["entity", target, rest @ ..] => {
                let found = self.select(source, target, false)?;
                let players: Vec<usize> = found
                    .iter()
                    .filter_map(|e| match e {
                        Ent::Player(uuid) => self.player_index(*uuid),
                        _ => None,
                    })
                    .collect();
                let label = if found.len() == 1 {
                    self.ent_label(found[0])
                } else {
                    format!("{} entities", found.len())
                };
                Ok((Place::Players(players), rest, label))
            }
            ["block", x, y, z, rest @ ..] => {
                let exec = self.ctx(source);
                let pos = self.exec_block_pos(&exec, &[x, y, z])?;
                Ok((
                    Place::Block(pos),
                    rest,
                    format!("{}, {}, {}", pos.x, pos.y, pos.z),
                ))
            }
            [] => Err(INCOMPLETE.to_owned()),
            _ => Err(INCORRECT.to_owned()),
        }
    }

    /// The stacks in the given slots of one place; players contribute their first one.
    fn read_slots(&self, place: &Place, slot_name: &str) -> Result<Vec<Option<ItemStack>>, String> {
        match place {
            Place::Players(players) => {
                let &first = players.first().ok_or("No player was found")?;
                let slots = slot_set(slot_name, None)
                    .ok_or_else(|| format!("The source does not have slot {slot_name}"))?;
                Ok(slots
                    .iter()
                    .map(|&s| self.players[first].inventory[usize::from(s)].clone())
                    .collect())
            }
            Place::Block(pos) => {
                let Some((items, _)) = self.chunks.container(*pos) else {
                    return Err(format!(
                        "Source position {}, {}, {} is not a container",
                        pos.x, pos.y, pos.z
                    ));
                };
                let slots = slot_set(slot_name, Some(items.len()))
                    .ok_or_else(|| format!("The source does not have slot {slot_name}"))?;
                Ok(slots
                    .iter()
                    .map(|&s| items[usize::from(s)].clone())
                    .collect())
            }
        }
    }

    fn item_command(&mut self, source: CommandSource, rest: &str) -> Result<(String, i32), String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let (mode, words) = match words.split_first() {
            Some((&"replace", tail)) => (Some(Mode::Replace), tail),
            Some((&"fill", tail)) => (Some(Mode::Fill), tail),
            Some((&"override", tail)) => (Some(Mode::Override), tail),
            Some((&"modify", tail)) => (None, tail),
            Some(_) => return Err(INCORRECT.to_owned()),
            None => return Err(INCOMPLETE.to_owned()),
        };
        let (place, words, label) = self.item_place(source, words)?;
        let [slot_name, words @ ..] = words else {
            return Err(INCOMPLETE.to_owned());
        };
        let Some(mode) = mode else {
            // `/item modify`: an inline item modifier (the vanilla jar has no named ones).
            let targets = self.validate_target(&place, slot_name)?;
            let modifier = modifier_argument(words)?;
            return self.item_modify(&place, slot_name, &targets, &modifier, &label);
        };
        let targets = self.validate_target(&place, slot_name)?;
        let items: Vec<Option<ItemStack>> = match words {
            ["with", item, tail @ ..] => {
                let mut stack = super::item::parse(item)?;
                match tail {
                    [] => {}
                    [count] => {
                        let n: i32 = count
                            .parse()
                            .map_err(|_| format!("Expected integer, found '{count}'"))?;
                        if n < 1 {
                            return Err(format!("Integer must not be less than 1, found {n}"));
                        }
                        let max = composter_data::items::max_stack_size(stack.item);
                        if n > i32::from(max) {
                            return Err(format!(
                                "{} can only stack up to {max}",
                                composter_data::items::name(stack.item).unwrap_or("minecraft:air")
                            ));
                        }
                        stack.count = n as u8;
                    }
                    _ => return Err(INCORRECT.to_owned()),
                }
                vec![Some(stack)]
            }
            ["from", kind @ ("entity" | "block"), tail @ ..] => {
                let line: Vec<&str> = std::iter::once(*kind).chain(tail.iter().copied()).collect();
                let (from, tail, _) = self.item_place(source, &line)?;
                let [from_slot, tail @ ..] = tail else {
                    return Err(INCOMPLETE.to_owned());
                };
                let mut items = self.read_slots(&from, from_slot)?;
                if !tail.is_empty() {
                    let modifier = modifier_argument(tail)?;
                    for item in &mut items {
                        *item = self.modified(&place, item.take(), &modifier);
                    }
                }
                items
            }
            [] => return Err(INCOMPLETE.to_owned()),
            _ => return Err(INCORRECT.to_owned()),
        };
        // Only an explicit "with <item>" is a known item. A single copied
        // stack is still a source range and has no item in the success text.
        let shown = if words.first() == Some(&"with") {
            items.first().and_then(|i| i.as_ref()).map(item_label)
        } else {
            None
        };
        let main_hand = matches!(*slot_name, "weapon" | "weapon.mainhand");
        let mut changed = 0;
        match &place {
            Place::Players(players) => {
                for &i in players {
                    for (k, &slot) in targets.iter().enumerate() {
                        let Some(item) = pick(&items, k, mode, targets.len()) else {
                            continue;
                        };
                        let slot = if slot == 0 && main_hand {
                            self.players[i].held
                        } else {
                            slot
                        };
                        // SlotRange counts accepted writes, not value differences.
                        if self.players[i].inventory[usize::from(slot)] != item {
                            self.players[i].put_slot(Slot::Inventory(slot), item);
                        }
                        changed += 1;
                    }
                }
            }
            Place::Block(pos) => {
                // validate_target checked the container. set_block_slot also
                // accepts a replacement equal to the stored stack.
                for (k, &slot) in targets.iter().enumerate() {
                    let Some(item) = pick(&items, k, mode, targets.len()) else {
                        continue;
                    };
                    if self.set_block_slot(*pos, slot, item) {
                        changed += 1;
                    }
                }
            }
        }
        if changed == 0 {
            return Err(match &shown {
                Some(item) => format!("No targets accepted item {item} into slot {slot_name}"),
                None => format!("No targets accepted item into slot {slot_name}"),
            });
        }
        let suffix = shown.map_or_else(String::new, |item| format!(" with {item}"));
        let text = match &place {
            Place::Block(pos) => format!(
                "Replaced {changed} slot(s) at {}, {}, {}{suffix}",
                pos.x, pos.y, pos.z
            ),
            Place::Players(players) if players.len() > 1 => {
                format!("Replaced slot(s) on {} entities{suffix}", players.len())
            }
            Place::Players(_) => format!("Replaced {changed} slot(s) on {label}{suffix}"),
        };
        Ok((text, changed))
    }

    /// `ItemCommands.modify`: runs `modifier` over the stacks in the target slots.
    fn item_modify(
        &mut self,
        place: &Place,
        slot_name: &str,
        targets: &[u8],
        modifier: &serde_json::Value,
        label: &str,
    ) -> Result<(String, i32), String> {
        let main_hand = matches!(slot_name, "weapon" | "weapon.mainhand");
        let mut changed = 0;
        // ItemCommands uses NON_EMPTY_SLOTS; an identity modifier still
        // counts, but an empty slot is not visited or reported as modified.
        let mut affected = 0;
        let mut name = label.to_owned();
        match place {
            Place::Players(players) => {
                for &i in players {
                    let before = changed;
                    for &slot in targets {
                        let slot = if slot == 0 && main_hand { self.players[i].held } else { slot };
                        let Some(old) = self.players[i].inventory[usize::from(slot)].clone() else {
                            continue;
                        };
                        let new = self.modified(place, Some(old), modifier);
                        if self.players[i].inventory[usize::from(slot)] != new {
                            self.players[i].put_slot(Slot::Inventory(slot), new);
                        }
                        changed += 1;
                    }
                    if changed > before {
                        affected += 1;
                        name.clone_from(&self.players[i].profile.name);
                    }
                }
            }
            Place::Block(pos) => {
                let Some((stacks, _)) = self.chunks.container(*pos) else {
                    return Err(format!(
                        "Target position {}, {}, {} is not a container",
                        pos.x, pos.y, pos.z
                    ));
                };
                let items: Vec<_> = targets.iter().filter_map(|&s| {
                    stacks[usize::from(s)].clone().map(|item| (s, item))
                }).collect();
                for (slot, old) in items {
                    let new = self.modified(place, Some(old), modifier);
                    if self.set_block_slot(*pos, slot, new) {
                        changed += 1;
                    }
                }
            }
        }
        if changed == 0 {
            return Err(format!("The target does not have slot {slot_name}"));
        }
        let text = match place {
            Place::Block(pos) => format!(
                "Modified {changed} slot(s) at {}, {}, {}", pos.x, pos.y, pos.z
            ),
            Place::Players(_) if affected > 1 => format!("Modified slot(s) on {affected} entities"),
            Place::Players(_) => format!("Modified {changed} slot(s) on {name}"),
        };
        Ok((text, changed))
    }

    /// The stack after the item modifier (`LootItemFunction.apply`); `None` for an empty slot or
    /// a stack the modifier discarded.
    fn modified(
        &mut self,
        place: &Place,
        stack: Option<ItemStack>,
        modifier: &serde_json::Value,
    ) -> Option<ItemStack> {
        let stack = stack?;
        let mut ctx = JsonContext::default();
        match place {
            Place::Players(players) => {
                if let Some(&i) = players.first() {
                    let p = &self.players[i];
                    ctx.origin = Some([p.position.x, p.position.y, p.position.z]);
                    ctx.this_entity = Some(player_info(p.inventory[usize::from(p.held)].as_ref()));
                }
            }
            Place::Block(pos) => {
                ctx.origin = Some([f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5]);
            }
        }
        let result = {
            let mut world = ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
            loot_json::apply_modifier(modifier, &ctx, &mut world, &mut self.rng, to_loot(&stack))
        };
        from_loot(&stack, &result)
    }

    /// The slots a target slot name selects, checked against the place.
    fn validate_target(&self, place: &Place, slot_name: &str) -> Result<Vec<u8>, String> {
        match place {
            Place::Players(players) => {
                if players.is_empty() {
                    return Err(format!("The target does not have slot {slot_name}"));
                }
                slot_set(slot_name, None)
                    .ok_or_else(|| format!("The target does not have slot {slot_name}"))
            }
            Place::Block(pos) => {
                let Some((items, _)) = self.chunks.container(*pos) else {
                    return Err(format!(
                        "Target position {}, {}, {} is not a container",
                        pos.x, pos.y, pos.z
                    ));
                };
                slot_set(slot_name, Some(items.len()))
                    .ok_or_else(|| format!("The target does not have slot {slot_name}"))
            }
        }
    }
}

/// What target slot `k` of `total` gets: `None` leaves the slot alone.
fn pick(
    items: &[Option<ItemStack>],
    k: usize,
    mode: Mode,
    total: usize,
) -> Option<Option<ItemStack>> {
    let _ = total;
    match mode {
        Mode::Replace => items.get(k).cloned(),
        Mode::Fill => items.get(k % items.len().max(1)).cloned(),
        Mode::Override => Some(items.get(k).cloned().flatten()),
    }
}
