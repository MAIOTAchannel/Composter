//! Per-connection representation of item-backed inventories. The core owns the
//! actual items; this cache only manages the names visible to this client.
//! Layout: Mojang FullContainerName / ContainerRegistryCleanupPacketPayload,
//! and the Bedrock bundle projection in Geyser's BundleCache (dynamic window
//! 125, bundle_id, Java list reversed then padded to 64).
use super::{
    ClientAction, ItemStackRequestEntry, MAIN_INVENTORY_SLOTS, Outcome, StackAction,
    StackResponseContainer, StackResponseSlot,
};
use super::{
    ContainerKind, FullContainerName, InventoryView, ItemInstance, ItemStack, Place, Stack, State,
    container_id, items, window_id,
};
use composter_bedrock_protocol::packets::InventoryContent;
use composter_core::bundle_move::BundleMove;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Registration {
    names: Vec<FullContainerName>,
    // The exact slot ids the owner received, not ids supplied by the client.
    root: Option<InventoryContent>,
    // At most 64 entries. A later request can refer to the last producer
    // of a dynamic slot by negative request id until that slot changes.
    producers: std::collections::BTreeMap<u8, i32>,
    resend: bool,
}

struct OwnerPlan {
    id: i32,
    expected: ItemStack,
    changed: [bool; CAPACITY],
}

pub(crate) struct BundleResponse {
    request_id: i32,
    owners: BTreeMap<Place, OwnerPlan>,
    chest: Option<composter_core::bundle_move::ChestSession>,
    peers: BTreeMap<Place, (u8, Option<ItemStack>)>,
}

const CAPACITY: usize = 64;
// Even an empty nested bundle costs four units. Bound malformed disk trees
// across every branch as well as bounding each list, not just recursion depth.
const MAX_NESTED: usize = CAPACITY / 4;

impl Stack {
    pub(super) fn new(item: ItemStack, id: i32) -> Self {
        let bundle = composter_data::items::name(item.item)
            .is_some_and(|name| name == "minecraft:bundle" || name.ends_with("_bundle"))
            .then_some(id);
        Self { item, id, bundle }
    }
}

#[derive(Default)]
pub(crate) struct Changes {
    pub content: Vec<InventoryContent>,
    pub removed: Vec<FullContainerName>,
    pub resend: Vec<Place>,
}

impl InventoryView {
    pub(super) fn instance(&self, stack: Option<&Stack>) -> ItemInstance {
        let bundle = stack.and_then(|st| st.bundle).filter(|id| {
            self.bundles
                .get(id)
                .is_some_and(|entry| entry.root.is_some())
        });
        items::inventory_instance(stack.map(|s| (s.item.clone(), s.id)), bundle)
    }

    pub(crate) fn place_instance(&self, place: Place) -> ItemInstance {
        self.instance(self.state.get(place).as_ref())
    }

    /// Compare committed state, never the tentative copy of a stack request.
    /// Closing a chest drops its members but leaves player-owned bundles live.
    pub(crate) fn bundle_changes(&mut self) -> Changes {
        let mut changes = Changes::default();
        let mut active = Vec::new();
        let mut see = |place: Place, slot: &Option<Stack>| {
            if let Some(stack) = slot
                && let Some(id) = stack.bundle
            {
                if let (Place::Container(i), Some(open)) = (place, self.open) {
                    // The computed result of a station is not a client slot.
                    if Place::is_station(open.kind) && Place::station_ui(open.kind, i).is_none() {
                        return;
                    }
                    if let ContainerKind::Mount { saddle, armor, .. } = open.kind
                        && ((i == 0 && !saddle) || (i == 1 && !armor))
                    {
                        return;
                    }
                }
                active.push((id, place));
            }
        };
        for (i, slot) in self.state.slots.iter().enumerate() {
            see(Place::Slot(i as u8), slot);
        }
        for (i, slot) in self.state.container.iter().enumerate() {
            see(Place::Container(i as u8), slot);
        }
        for (i, slot) in self.state.craft.iter().enumerate() {
            see(Place::Craft(i as u8), slot);
        }
        see(Place::Cursor, &self.state.cursor);
        see(Place::CreatedOutput, &self.state.created);
        self.bundles.retain(|id, registration| {
            let Some((_, place)) = active.iter().find(|(key, _)| key == id) else {
                changes.removed.append(&mut registration.names);
                return false;
            };
            if std::mem::take(&mut registration.resend)
                && let Some(root) = &mut registration.root
            {
                // The carried bundle may have moved as a whole since its
                // previous announcement, acquiring a new stack network id.
                root.storage_item.stack_network_id = self.state.get(*place).map(|s| s.id);
                changes.content.push(root.clone());
            }
            true
        });
        for (id, place) in active {
            if self.bundles.contains_key(&id) {
                continue;
            }
            let Some(stack) = self.state.get(place) else {
                continue;
            };
            let mut tree = Vec::new();
            let mut budget = MAX_NESTED;
            // The projection is atomic. Withhold the tag and every child on
            // malformed/unrepresentable input. Never edit source components.
            let mut registration = Registration::default();
            if project(&mut self.state, stack, &mut tree, &mut budget).is_some() {
                registration
                    .names
                    .extend(tree.iter().map(|packet| packet.container));
                registration.root = tree.last().cloned();
                changes.content.extend(tree);
                changes.resend.push(place);
            }
            self.bundles.insert(id, registration);
        }
        changes
    }
}

/// One ordinary Take/Place with exactly one dynamic endpoint.
struct Edit<'a> {
    dynamic: &'a super::StackSlot,
    other: &'a super::StackSlot,
    count: u8,
    deposit: bool,
}

impl<'a> Edit<'a> {
    fn parse(action: &'a StackAction) -> Option<Self> {
        let (StackAction::Take {
            count,
            source,
            destination,
        }
        | StackAction::Place {
            count,
            source,
            destination,
        }) = action
        else {
            return None;
        };
        let (dynamic, other, deposit) =
            if destination.container.container_id == container_id::DYNAMIC {
                (destination, source, true)
            } else if source.container.container_id == container_id::DYNAMIC {
                (source, destination, false)
            } else {
                return None;
            };
        Some(Self {
            dynamic,
            other,
            count: *count,
            deposit,
        })
    }
}

/// A slot written earlier in this request has no published network id yet.
/// The only possible references are the current negative request id, or 0
/// if the slot is now empty. Never accept its previous occupant's id.
fn predicted_id(claim: i32, request_id: i32, empty: bool) -> bool {
    (claim < 0 && claim == request_id) || (claim == 0 && empty)
}

impl InventoryView {
    /// The pinned 2225/2259 action variant list uses ordinary Take/Place
    /// with FullContainerName. Do not invent deprecated container opcodes.
    pub(crate) fn prepare_bundle(
        &mut self,
        request: &ItemStackRequestEntry,
    ) -> Option<Result<(ClientAction, BundleResponse), Outcome>> {
        if request.unsupported || !request.actions.iter().any(|a| Edit::parse(a).is_some()) {
            return None;
        }
        let request_id = request.request_id;
        let mut touched = Vec::new();
        // Collect every affected view up front, even if the first edit
        // fails and subsequent peer slots also need correction.
        for edit in request.actions.iter().filter_map(Edit::parse) {
            if let Some(peer) = Place::resolve(edit.other, self.open) {
                touched.push(peer);
            }
            if let Some(id) = edit
                .dynamic
                .container
                .dynamic_id
                .and_then(|d| i32::try_from(d).ok())
                && let Some(reg) = self.bundles.get_mut(&id)
            {
                reg.resend = true;
                if let Some(owner) = self.carried_owner(id) {
                    touched.push(owner);
                }
            }
        }
        Some(
            self.plan_bundle(request).ok_or_else(|| {
                Self::refuse(request_id, touched, "invalid carried bundle transfer")
            }),
        )
    }

    pub(crate) fn bind_bundle_chest(&mut self, id: composter_core::bundle_move::ChestSession) {
        if matches!(
            self.open.map(|o| o.kind),
            Some(ContainerKind::Generic { rows: 3 | 6 })
        ) {
            self.bundle_chest = Some(id);
        }
    }

    fn carried_owner(&self, id: i32) -> Option<Place> {
        (0..MAIN_INVENTORY_SLOTS)
            .map(Place::Slot)
            .chain([Place::Cursor])
            .find(|p| self.state.get(*p).is_some_and(|s| s.bundle == Some(id)))
    }

    fn plan_bundle(
        &self,
        request: &ItemStackRequestEntry,
    ) -> Option<(ClientAction, BundleResponse)> {
        let request_id = request.request_id;
        let mut owners = BTreeMap::new();
        let mut peers: BTreeMap<Place, (u8, Option<ItemStack>)> = BTreeMap::new();
        let mut moves = Vec::new();
        for action in &request.actions {
            let Edit {
                dynamic,
                other,
                count,
                deposit,
            } = Edit::parse(action)?;
            let id = i32::try_from(dynamic.container.dynamic_id?).ok()?;
            let owner = self.carried_owner(id)?;
            let registered = self.bundles.get(&id)?;
            let root = registered.root.as_ref()?;
            let peer = Place::resolve(other, self.open)?;
            if peer == owner
                || owners.contains_key(&peer)
                || peers.contains_key(&owner)
                || dynamic.container != root.container
            {
                return None;
            }
            let plan = match owners.entry(owner) {
                std::collections::btree_map::Entry::Vacant(e) => e.insert(OwnerPlan {
                    id,
                    expected: self.state.get(owner)?.item,
                    changed: [false; CAPACITY],
                }),
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            };
            // The predicted slot IDs and compacted order belong to this owner,
            // not to another dynamic container in the same request.
            let mut entries = composter_core::item_wire::bundle_contents(&plan.expected)?;
            entries.reverse();
            let i = usize::from(dynamic.slot);
            let slot = root.content.get(i)?;
            let claimed = dynamic.stack_network_id;
            if *plan.changed.get(i)? {
                if !predicted_id(claimed, request_id, entries.get(i).is_none()) {
                    return None;
                }
            } else if claimed < 0 {
                if claimed == request_id
                    || registered.producers.get(&dynamic.slot) != Some(&claimed)
                {
                    return None;
                }
            } else if slot.stack_network_id.unwrap_or(0) != claimed {
                return None;
            }
            let chest = match peer {
                Place::Container(_)
                    if other.container.container_id == container_id::LEVEL_ENTITY =>
                {
                    Some(self.bundle_chest?)
                }
                Place::Container(_) => return None,
                _ => None,
            };
            let item = if let Some((_, prior)) = peers.get(&peer) {
                if !predicted_id(other.stack_network_id, request_id, prior.is_none()) {
                    return None;
                }
                prior.clone()
            } else {
                self.verify(&self.state, request_id, &[], peer, other)
                    .ok()?;
                self.state.get(peer).map(|s| s.item)
            };
            let movement = BundleMove {
                owner: owner.to_core_slot()?,
                bundle: plan.expected.clone(),
                peer: peer.to_core_slot()?,
                chest,
                other: item,
                index: dynamic.slot,
                count,
                deposit,
            };
            let (next, remaining) = movement.plan()?;
            let mut next_entries = composter_core::item_wire::bundle_contents(&next)?;
            next_entries.reverse();
            // A merge or removal may reindex several subsequent slots.
            for (n, dirty) in plan.changed.iter_mut().enumerate() {
                *dirty |= entries.get(n) != next_entries.get(n);
            }
            plan.expected = next;
            peers.insert(peer, (other.container.container_id, remaining));
            moves.push(movement);
        }
        if owners.iter().all(|(&place, plan)| {
            self.state
                .get(place)
                .is_some_and(|s| s.item == plan.expected)
        }) && peers
            .iter()
            .all(|(&p, (_, stack))| self.state.get(p).map(|s| s.item) == *stack)
        {
            return None;
        }
        let response = BundleResponse {
            request_id,
            owners,
            chest: moves.iter().find_map(|m| m.chest),
            peers,
        };
        let action = if moves.len() == 1 {
            ClientAction::BundleMove(Box::new(moves.pop()?))
        } else {
            ClientAction::BundleMoves(moves)
        };
        Some((action, response))
    }

    /// Run only after the core sync. A real inventory event may have vetoed
    /// the request or replaced a stack. Check every peer, not just the last.
    pub(crate) fn complete_bundle(&mut self, pending: BundleResponse) -> Outcome {
        let BundleResponse {
            request_id,
            owners,
            chest,
            peers,
        } = pending;
        let mut resend: Vec<_> = owners.keys().copied().collect();
        if chest.is_some() && chest != self.bundle_chest {
            // A different window must never receive an old window's ids.
            resend.extend(
                peers
                    .keys()
                    .copied()
                    .filter(|p| !matches!(p, Place::Container(_))),
            );
            return Self::refuse(request_id, resend, "bundle storage window changed");
        }
        resend.extend(peers.keys().copied());
        let reject = || Self::refuse(request_id, resend.clone(), "bundle transfer not committed");
        if peers
            .iter()
            .any(|(&p, (_, item))| self.state.get(p).map(|s| s.item) != *item)
        {
            return reject();
        }
        // Prepare every projection before publishing any of them. A plugin may
        // have replaced a later owner while the core was validating the batch.
        let mut projections = Vec::with_capacity(owners.len());
        for (owner, plan) in owners {
            let Some(mut stack) = self.state.get(owner) else {
                return reject();
            };
            if stack.item != plan.expected {
                return reject();
            }
            let Some(previous) = self.bundles.get(&plan.id).and_then(|r| r.root.as_ref()) else {
                return reject();
            };
            stack.bundle = Some(plan.id);
            let mut tree = Vec::new();
            let mut budget = 0;
            if project(&mut self.state, stack.clone(), &mut tree, &mut budget).is_none() {
                return reject();
            }
            let Some(mut root) = tree.pop() else {
                return reject();
            };
            let mut slots = Vec::new();
            for (i, (before, after)) in previous.content.iter().zip(&mut root.content).enumerate() {
                let fresh = after.stack_network_id;
                after.stack_network_id = before.stack_network_id;
                if before == after {
                    if !plan.changed[i] {
                        continue;
                    }
                } else {
                    after.stack_network_id = fresh;
                }
                slots.push(StackResponseSlot {
                    slot: i as u8,
                    hotbar_slot: i as u8,
                    count: after.count as u8,
                    stack_network_id: after.stack_network_id.unwrap_or(0),
                    ..Default::default()
                });
            }
            projections.push((owner, plan.id, stack, root, slots));
        }
        let mut changes = Vec::new();
        let mut dynamic = Vec::new();
        for (owner, id, stack, root, slots) in projections {
            let registered = self
                .bundles
                .get_mut(&id)
                .expect("validated bundle registration");
            for slot in &slots {
                registered.producers.insert(slot.slot, request_id);
            }
            dynamic.push(StackResponseContainer {
                container: root.container,
                slots,
            });
            registered.root = Some(root);
            registered.resend = true;
            self.state.set(owner, Some(stack));
            changes.push((owner, owner.canonical(self.open).0));
        }
        changes.extend(peers.iter().map(|(&p, (container, _))| (p, *container)));
        self.record_history(
            request_id,
            changes
                .iter()
                .map(|(place, _)| (*place, self.state.get(*place).map_or(0, |s| s.id)))
                .collect(),
        );
        let mut response = self.accept(request_id, &changes);
        response.containers.extend(dynamic);
        Outcome {
            response,
            actions: Vec::new(),
            resend,
        }
    }
}

fn project(
    state: &mut State,
    stack: Stack,
    tree: &mut Vec<InventoryContent>,
    budget: &mut usize,
) -> Option<ItemInstance> {
    let instance = items::inventory_instance(Some((stack.item.clone(), stack.id)), stack.bundle);
    if instance.network_id == 0 {
        return None;
    }
    if let Some(id) = stack.bundle {
        // Item extras also have a size limit; never publish a dangling name.
        if instance.extra.data().ok()?.nbt?.get_i32("bundle_id")? != id {
            return None;
        }
        let entries = composter_core::item_wire::bundle_contents(&stack.item)?;
        let mut content = Vec::with_capacity(CAPACITY);
        for entry in entries.into_iter().rev() {
            let child = Stack::new(entry, state.fresh_id());
            if child.bundle.is_some() {
                *budget = budget.checked_sub(1)?;
            }
            content.push(project(state, child, tree, budget)?);
        }
        content.resize(CAPACITY, ItemInstance::AIR);
        tree.push(InventoryContent {
            window_id: window_id::DYNAMIC,
            content,
            container: FullContainerName {
                container_id: container_id::DYNAMIC,
                dynamic_id: Some(id as u32),
            },
            storage_item: instance.clone(),
        });
    }
    Some(instance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_core::session::{ItemMeta, Slot};
    use composter_nbt::{Compound, Tag};
    use composter_world::ItemDiskComponents;

    fn bundle(entries: Vec<Tag>) -> ItemStack {
        let mut bundle = ItemStack::new(composter_data::items::id("minecraft:bundle").unwrap(), 1);
        let components = Compound::new().with("minecraft:bundle_contents", Tag::List(entries));
        bundle.meta = Some(std::sync::Arc::new(ItemMeta {
            disk_components: Some(ItemDiskComponents::from_nbt(components).unwrap()),
            ..Default::default()
        }));
        bundle
    }

    fn entry(name: &str, count: i32) -> Tag {
        Tag::Compound(
            Compound::new()
                .with("id", name)
                .with("count", Tag::Int(count)),
        )
    }

    #[test]
    fn a_new_window_cannot_inherit_chest_edits_or_their_completion() {
        use composter_bedrock_protocol::packets::{StackSlot, stack_status};
        use composter_core::{bundle_move::ChestSession, extension::ContainerId};

        let mut view = InventoryView::new(false);
        let carried = ItemStack::new(composter_data::items::id("minecraft:bundle").unwrap(), 1);
        let item = ItemStack::new(composter_data::items::id("minecraft:diamond").unwrap(), 5);
        view.set_from_core(Slot::Inventory(0), Some(carried));
        let dynamic = view.bundle_changes().content[0].container;
        let request = |v: &InventoryView| ItemStackRequestEntry {
            request_id: -1,
            actions: vec![StackAction::Place {
                count: 2,
                source: StackSlot {
                    container: FullContainerName::new(container_id::LEVEL_ENTITY),
                    slot: 0,
                    stack_network_id: v.item(Place::Container(0)).unwrap().1,
                },
                destination: StackSlot {
                    container: dynamic,
                    slot: 0,
                    stack_network_id: 0,
                },
            }],
            ..Default::default()
        };
        let grid = ContainerKind::Generic { rows: 3 };
        let chest = ChestSession {
            container: ContainerId(17),
            revision: 1,
        };
        view.open_container(grid, &[Some(item.clone())]);
        assert!(matches!(view.prepare_bundle(&request(&view)), Some(Err(_))));
        view.bind_bundle_chest(chest);
        let Some(Ok((_, pending))) = view.prepare_bundle(&request(&view)) else {
            panic!("physical chest");
        };
        view.close_container();
        view.open_container(grid, &[Some(item.clone())]);
        assert!(matches!(view.prepare_bundle(&request(&view)), Some(Err(_))));
        view.bind_bundle_chest(ChestSession {
            revision: 2,
            ..chest
        });
        let result = view.complete_bundle(pending);
        assert_eq!(result.response.status, stack_status::ERROR);
        assert_eq!(result.resend, vec![Place::Slot(0)]);
        assert_eq!(view.item(Place::Container(0)).unwrap().0, item);
        view.open_container(ContainerKind::Hopper, &[Some(item)]);
        view.bind_bundle_chest(chest);
        assert!(matches!(view.prepare_bundle(&request(&view)), Some(Err(_))));
    }

    #[test]
    fn nested_bundle_tree_publishes_children_first_and_retires_exactly_once() {
        let item = bundle(vec![
            entry("minecraft:diamond", 3),
            entry("minecraft:red_bundle", 1),
        ]);
        let mut view = InventoryView::new(false);
        view.set_from_core(Slot::Inventory(0), Some(item.clone()));
        let changes = view.bundle_changes();
        assert_eq!(changes.content.len(), 2);
        let inner = &changes.content[0];
        let outer = &changes.content[1];
        assert_eq!(inner.storage_item, outer.content[0]);
        assert_eq!(outer.content[1].count, 3);
        assert!(outer.content[2..].iter().all(|i| i == &ItemInstance::AIR));
        assert_eq!(outer.storage_item, view.place_instance(Place::Slot(0)));
        assert_ne!(outer.container, inner.container);
        assert_ne!(
            outer.content[1].stack_network_id,
            outer.content[0].stack_network_id
        );
        view.set_from_core(Slot::Inventory(0), Some(item.clone()));
        assert!(view.bundle_changes().content.is_empty());
        assert_eq!(view.item(Place::Slot(0)).unwrap().0, item);
        view.open_container(ContainerKind::Generic { rows: 1 }, &[]);
        view.close_container();
        assert!(view.bundle_changes().removed.is_empty());
        view.set_from_core(Slot::Inventory(0), None);
        assert_eq!(
            view.bundle_changes().removed,
            vec![inner.container, outer.container]
        );
        assert!(view.bundle_changes().removed.is_empty());
    }

    #[test]
    fn unrepresentable_bundles_never_leave_a_partial_registry_or_lose_contents() {
        for entries in [
            vec![
                entry("minecraft:unknown", 1),
                entry("minecraft:red_bundle", 1),
            ],
            vec![entry("minecraft:bundle", 1); 17],
            vec![entry("minecraft:stone", 1); 65],
            vec![entry("minecraft:diamond", 0)],
        ] {
            let item = bundle(entries);
            let mut view = InventoryView::new(false);
            view.open_container(ContainerKind::Generic { rows: 1 }, &[Some(item.clone())]);
            assert!(view.bundle_changes().content.is_empty());
            assert!(
                view.container_content()[0]
                    .extra
                    .data()
                    .unwrap()
                    .nbt
                    .is_none_or(|nbt| nbt.get("bundle_id").is_none())
            );
            assert_eq!(view.item(Place::Container(0)).unwrap().0, item);
            view.close_container();
            assert!(view.bundle_changes().removed.is_empty());
        }
    }
}
