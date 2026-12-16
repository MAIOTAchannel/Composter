use super::*;
use crate::bundle_move::BundleMove;
use crate::item_wire::bundle_contents;

fn transaction(r: &Rig, peer: u8, index: u8, count: u8, deposit: bool) -> ClientAction {
    ClientAction::BundleMove(Box::new(BundleMove {
        owner: inv(0),
        chest: None,
        bundle: r.at(0).unwrap(),
        peer: inv(peer),
        other: r.at(peer),
        index,
        count,
        deposit,
    }))
}

#[test]
fn capacity_and_reversed_order_conserve_every_stack() {
    let mut r = survival();
    let original = named("minecraft:bundle", 1, "Travel");
    r.put(inv(0), Some(original.clone()));
    r.put(inv(1), st("minecraft:stone", 61));
    r.put(inv(2), st("minecraft:ender_pearl", 2));
    r.act(transaction(&r, 1, 0, 60, true));
    // A pearl occupies 4/64, not one. Sixty stone only leave room for one.
    r.reject(transaction(&r, 2, 1, 2, true), &[inv(0), inv(2)]);
    r.act(transaction(&r, 2, 1, 1, true));
    let full = r.at(0).unwrap();
    assert_eq!(
        bundle_contents(&full).unwrap(),
        vec![
            stack("minecraft:ender_pearl", 1),
            stack("minecraft:stone", 60)
        ]
    );
    assert_eq!(r.at(1), st("minecraft:stone", 1));
    assert_eq!(r.at(2), st("minecraft:ender_pearl", 1));
    r.reject(transaction(&r, 1, 0, 1, true), &[inv(0), inv(1)]);
    r.act(transaction(&r, 1, 0, 60, false));
    r.act(transaction(&r, 2, 0, 1, false));
    assert_eq!(r.at(1), st("minecraft:stone", 61));
    assert_eq!(r.at(2), st("minecraft:ender_pearl", 2));
    assert_eq!(r.at(0), Some(original));
}

#[test]
fn cancelled_or_changed_peer_is_not_committed() {
    for cancel in [true, false] {
        let (mut r, _) = Rig::scripted(GameMode::Survival, move |api, event| {
            if let Event::InventoryAction {
                player, cancelled, ..
            } = event
            {
                if cancel {
                    *cancelled = true;
                } else {
                    api.set_slot(*player, inv(1), st("minecraft:apple", 1));
                }
            }
        });
        r.put(inv(0), st("minecraft:blue_bundle", 1));
        r.put(inv(1), st("minecraft:stone", 5));
        r.act(transaction(&r, 1, 0, 2, true));
        assert_eq!(r.at(0), st("minecraft:blue_bundle", 1));
        assert_eq!(
            r.at(1),
            if cancel {
                st("minecraft:stone", 5)
            } else {
                st("minecraft:apple", 1)
            }
        );
    }
}

#[test]
fn non_plain_children_and_stale_snapshots_do_not_change_either_side() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:bundle", 1));
    for item in [
        named("minecraft:diamond", 1, "Keep"),
        stack("minecraft:bundle", 1),
        stack("minecraft:shulker_box", 1),
    ] {
        r.put(inv(1), Some(item));
        r.reject(transaction(&r, 1, 0, 1, true), &[inv(0), inv(1)]);
    }
    r.put(inv(1), st("minecraft:stone", 5));
    let old = transaction(&r, 1, 0, 2, true);
    r.act(old.clone());
    r.reject(old, &[inv(0), inv(1)]);
    assert_eq!(
        bundle_contents(&r.at(0).unwrap()).unwrap(),
        vec![stack("minecraft:stone", 2)]
    );
    assert_eq!(r.at(1), st("minecraft:stone", 3));
}

fn two_deposits(r: &Rig) -> Vec<BundleMove> {
    let first = BundleMove {
        owner: inv(0),
        chest: None,
        bundle: r.at(0).unwrap(),
        peer: inv(1),
        other: r.at(1),
        index: 0,
        count: 4,
        deposit: true,
    };
    let second = BundleMove {
        owner: inv(0),
        chest: None,
        bundle: first.plan().unwrap().0,
        peer: inv(2),
        other: r.at(2),
        index: 1,
        count: 2,
        deposit: true,
    };
    vec![first, second]
}

fn seed_batch(r: &mut Rig) {
    r.put(inv(0), st("minecraft:blue_bundle", 1));
    r.put(inv(1), st("minecraft:stone", 5));
    r.put(inv(2), st("minecraft:gold_ingot", 2));
}

#[test]
fn a_late_veto_or_plugin_write_cannot_commit_a_prefix() {
    for cancel in [true, false] {
        let (mut r, _) = Rig::scripted(GameMode::Survival, move |api, event| {
            if let Event::InventoryAction {
                player,
                op: InventoryOp::Move { from, .. },
                cancelled,
                ..
            } = event
                && *from == inv(2)
            {
                if cancel {
                    *cancelled = true;
                } else {
                    // A plugin updates the FIRST source during the SECOND event.
                    api.set_slot(*player, inv(1), st("minecraft:apple", 1));
                }
            }
        });
        seed_batch(&mut r);
        r.act(ClientAction::BundleMoves(two_deposits(&r)));
        assert_eq!(r.at(0), st("minecraft:blue_bundle", 1));
        assert_eq!(r.at(2), st("minecraft:gold_ingot", 2));
        assert_eq!(
            r.at(1),
            if cancel {
                st("minecraft:stone", 5)
            } else {
                st("minecraft:apple", 1)
            }
        );
    }
}

#[test]
fn each_step_must_match_the_previous_result_and_final_writes_are_coalesced() {
    let mut r = survival();
    seed_batch(&mut r);
    let batch = two_deposits(&r);
    let mut stale = batch.clone();
    stale[1].bundle = stale[0].bundle.clone();
    r.reject(ClientAction::BundleMoves(stale), &[inv(0), inv(1), inv(2)]);
    let mut too_many = batch.clone();
    too_many[1].count = 3;
    r.reject(
        ClientAction::BundleMoves(too_many),
        &[inv(0), inv(1), inv(2)],
    );
    let updates = r.act(ClientAction::BundleMoves(batch.clone()));
    assert_eq!(r.at(1), st("minecraft:stone", 1));
    assert_eq!(r.at(2), None);
    assert_eq!(
        bundle_contents(&r.at(0).unwrap()).unwrap(),
        vec![
            stack("minecraft:gold_ingot", 2),
            stack("minecraft:stone", 4)
        ]
    );
    for slot in [inv(0), inv(1), inv(2)] {
        let sent = updates
            .iter()
            .filter(|u| matches!(u, ViewUpdate::SetSlot {slot: s, ..} if *s == slot));
        assert_eq!(sent.count(), 1, "no intermediate slot: {slot:?}");
    }
    r.reject(ClientAction::BundleMoves(batch), &[inv(0), inv(1), inv(2)]);
}

const BLOCK: BlockPos = BlockPos::new(3, -60, 0);

fn open_storage(r: &mut Rig, at: BlockPos) -> Option<crate::bundle_move::ChestSession> {
    r.c.send(ClientAction::UseItemOn {
        hand: crate::session::Hand::Main,
        pos: at,
        face: composter_world::Face::Up,
        cursor: [0.5; 3],
    });
    step(&mut r.g);
    r.c.drain().into_iter().find_map(|u| match u {
        ViewUpdate::BundleChest(binding) => Some(binding),
        _ => None,
    })
}

fn storage_edit(r: &Rig, slot: u8, count: u8) -> BundleMove {
    let binding = r.g.bundle_chest(0).unwrap();
    BundleMove {
        owner: inv(0),
        bundle: r.at(0).unwrap(),
        chest: Some(binding),
        peer: Slot::Container(slot),
        other: r.g.open_container_slot(0, slot).unwrap(),
        index: 0,
        count,
        deposit: true,
    }
}

fn basic_chest(r: &mut Rig, pos: BlockPos) -> crate::extension::ContainerId {
    assert!(r.g.set_block(
        pos,
        composter_data::blocks::default_state("minecraft:chest").unwrap()
    ));
    let id = r.g.block_container(pos).unwrap();
    assert!(r.g.set_container_slot(id, 0, st("minecraft:diamond", 7)));
    id
}

#[test]
fn closing_reopening_or_switching_identical_chests_rejects_stale_transfers() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:bundle", 1));
    let other = BlockPos::new(0, -60, 3);
    let a = basic_chest(&mut r, BLOCK);
    let b = basic_chest(&mut r, other);
    let old = open_storage(&mut r, BLOCK).unwrap();
    let request = ClientAction::BundleMove(Box::new(storage_edit(&r, 0, 3)));
    for destination in [None, Some(BLOCK), Some(other)] {
        r.c.send(ClientAction::CloseContainer);
        step(&mut r.g);
        r.c.drain();
        if let Some(pos) = destination {
            assert_ne!(open_storage(&mut r, pos).unwrap(), old);
        }
        r.c.send(request.clone());
        step(&mut r.g);
        r.c.drain();
        assert_eq!(r.at(0), st("minecraft:bundle", 1));
        for id in [a, b] {
            assert_eq!(
                r.g.container_items(id).unwrap()[0],
                st("minecraft:diamond", 7)
            );
        }
    }
}

#[test]
fn cancelling_or_replacing_storage_during_a_later_event_keeps_both_sides_intact() {
    for cancel in [true, false] {
        let (mut r, _) = Rig::scripted(GameMode::Survival, move |api, event| {
            if let Event::InventoryAction {
                player,
                op:
                    InventoryOp::Move {
                        from: Slot::Container(1),
                        ..
                    },
                cancelled,
                ..
            } = event
            {
                if cancel {
                    *cancelled = true;
                } else {
                    let other = api.create_container(3, "Other").unwrap();
                    assert!(api.set_container_slot(other, 0, st("minecraft:diamond", 7)));
                    assert!(api.set_container_slot(other, 1, st("minecraft:diamond", 2)));
                    assert!(api.open_container(*player, other));
                }
            }
        });
        r.put(inv(0), st("minecraft:bundle", 1));
        let id = basic_chest(&mut r, BLOCK);
        assert!(r.g.set_container_slot(id, 1, st("minecraft:diamond", 2)));
        open_storage(&mut r, BLOCK).unwrap();
        let first = storage_edit(&r, 0, 4);
        let mut second = storage_edit(&r, 1, 2);
        second.bundle = first.plan().unwrap().0;
        r.c.send(ClientAction::BundleMoves(vec![first, second]));
        step(&mut r.g);
        assert_eq!(r.at(0), st("minecraft:bundle", 1));
        let actual = r.g.open_container_of(r.c.uuid).unwrap();
        assert_eq!(actual == id, cancel);
        for check in [id, actual] {
            let chest = r.g.container_items(check).unwrap();
            assert_eq!(chest[0], st("minecraft:diamond", 7));
            assert_eq!(chest[1], st("minecraft:diamond", 2));
        }
    }
}

#[test]
fn one_bundle_batch_updates_both_physical_halves_of_a_double_chest() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:bundle", 1));
    let right = BlockPos::new(BLOCK.x + 1, BLOCK.y, BLOCK.z);
    for (pos, side) in [(BLOCK, "left"), (right, "right")] {
        let state = composter_data::blocks::state_from_properties(
            "minecraft:chest",
            &[
                ("facing", "north"),
                ("type", side),
                ("waterlogged", "false"),
            ],
        )
        .unwrap();
        assert!(r.g.set_block(pos, state));
    }
    let a = r.g.block_container(BLOCK).unwrap();
    let b = r.g.block_container(right).unwrap();
    assert!(r.g.set_container_slot(a, 26, st("minecraft:diamond", 2)));
    assert!(r.g.set_container_slot(b, 0, st("minecraft:diamond", 5)));
    open_storage(&mut r, BLOCK).unwrap();
    let first = storage_edit(&r, 0, 3);
    let mut second = storage_edit(&r, 53, 2);
    second.bundle = first.plan().unwrap().0;
    r.c.send(ClientAction::BundleMoves(vec![first, second]));
    step(&mut r.g);
    assert_eq!(r.g.container_items(a).unwrap()[26], None);
    assert_eq!(
        r.g.container_items(b).unwrap()[0],
        st("minecraft:diamond", 2)
    );
    assert_eq!(
        bundle_contents(&r.at(0).unwrap()).unwrap(),
        vec![stack("minecraft:diamond", 5)]
    );
}

#[test]
fn second_owner_veto_or_stale_snapshot_rolls_back_both_bundles() {
    for cancel in [false, true] {
        let (mut r, _) = Rig::scripted(GameMode::Survival, move |_, event| {
            if let Event::InventoryAction {
                op: InventoryOp::Move { to, .. },
                cancelled,
                ..
            } = event
                && *to == inv(1)
            {
                *cancelled = cancel;
            }
        });
        r.put(inv(0), st("minecraft:blue_bundle", 1));
        r.put(inv(1), st("minecraft:red_bundle", 1));
        r.put(inv(2), st("minecraft:diamond", 8));
        let first = BundleMove {
            owner: inv(0),
            chest: None,
            bundle: r.at(0).unwrap(),
            peer: inv(2),
            other: r.at(2),
            index: 0,
            count: 5,
            deposit: true,
        };
        let second = BundleMove {
            owner: inv(1),
            bundle: r.at(1).unwrap(),
            other: first.plan().unwrap().1,
            count: 2,
            ..first.clone()
        };
        let mut stale = second.clone();
        stale.other = first.other.clone();
        r.reject(
            ClientAction::BundleMoves(vec![first.clone(), stale]),
            &[inv(0), inv(1), inv(2)],
        );
        r.act(ClientAction::BundleMoves(vec![first, second]));
        if cancel {
            assert_eq!(r.at(0), st("minecraft:blue_bundle", 1));
            assert_eq!(r.at(1), st("minecraft:red_bundle", 1));
            assert_eq!(r.at(2), st("minecraft:diamond", 8));
        } else {
            for (i, count) in [(0, 5), (1, 2)] {
                assert_eq!(
                    bundle_contents(&r.at(i).unwrap()).unwrap(),
                    vec![stack("minecraft:diamond", count)]
                );
            }
            assert_eq!(r.at(2), st("minecraft:diamond", 1));
        }
    }
}
