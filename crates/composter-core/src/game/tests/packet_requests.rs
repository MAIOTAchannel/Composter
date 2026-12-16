//! Requests only a vanilla client sends (the options screen, F3+I, the command minecart editor,
//! the spectator camera) and the tick manager, damage event and recipe book settings updates.

use super::*;
use crate::extension::DamageCause;
use composter_world::Difficulty;

fn op(g: &mut Game, c: &mut Client) {
    let name = player(g, c).profile.name.clone();
    CoreApi::set_op(g, c.uuid, &name, true);
    c.drain();
}

fn difficulties(updates: &[ViewUpdate]) -> Vec<Difficulty> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Difficulty(d) => Some(*d),
            _ => None,
        })
        .collect()
}

#[test]
fn only_operators_change_the_difficulty_and_a_lock_keeps_it() {
    let mut g = game(4, 4);
    let mut guest = loaded(&mut g, "Guest", 2);
    let mut admin = loaded(&mut g, "Admin", 2);
    op(&mut g, &mut admin);
    guest.drain();

    guest.send(ClientAction::RequestDifficulty(Difficulty::Hard));
    guest.send(ClientAction::LockDifficulty(true));
    step(&mut g);
    assert_eq!(g.world.difficulty, Difficulty::Normal);
    assert!(!g.world.difficulty_locked);

    admin.send(ClientAction::RequestDifficulty(Difficulty::Hard));
    step(&mut g);
    assert_eq!(g.world.difficulty, Difficulty::Hard);
    // Everybody is told, not only the operator.
    assert_eq!(difficulties(&guest.drain()), [Difficulty::Hard]);
    assert_eq!(difficulties(&admin.drain()), [Difficulty::Hard]);

    admin.send(ClientAction::LockDifficulty(true));
    step(&mut g);
    assert!(g.world.difficulty_locked);
    assert!(
        guest
            .drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::DifficultyLocked(true)))
    );

    // The options screen cannot change a locked difficulty; the command still can.
    admin.send(ClientAction::RequestDifficulty(Difficulty::Easy));
    step(&mut g);
    assert_eq!(g.world.difficulty, Difficulty::Hard);
    g.console_command("difficulty easy");
    assert_eq!(g.world.difficulty, Difficulty::Easy);

    // A player that joins later learns about the lock.
    let mut late = join(&mut g, "Late", 2);
    step(&mut g);
    assert!(
        late.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::DifficultyLocked(true)))
    );

    admin.send(ClientAction::LockDifficulty(false));
    step(&mut g);
    assert!(!g.world.difficulty_locked);
}

#[test]
fn the_tick_manager_is_announced_on_join_and_on_every_change() {
    let mut g = game(4, 4);
    let mut admin = loaded(&mut g, "Admin", 2);
    op(&mut g, &mut admin);
    let mut early = join(&mut g, "Early", 2);
    step(&mut g);
    let joined = early.drain();
    assert!(joined.iter().any(
        |u| matches!(u, ViewUpdate::TickingState { rate, frozen } if *rate == 20.0 && !frozen)
    ));
    assert!(
        joined
            .iter()
            .any(|u| matches!(u, ViewUpdate::TickingStep(0)))
    );

    admin.drain();
    g.console_command("tick rate 40");
    g.console_command("tick freeze");
    g.console_command("tick step 3");
    let updates = admin.drain();
    let states: Vec<(f32, bool)> = updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::TickingState { rate, frozen } => Some((*rate, *frozen)),
            _ => None,
        })
        .collect();
    assert_eq!(states, [(40.0, false), (40.0, true)]);
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::TickingStep(3)))
    );

    g.console_command("tick step stop");
    g.console_command("tick unfreeze");
    let updates = admin.drain();
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::TickingStep(0)))
    );
    assert!(updates.iter().any(
        |u| matches!(u, ViewUpdate::TickingState { rate, frozen } if *rate == 40.0 && !frozen)
    ));

    // Someone joining while the game is frozen is told so at once.
    g.console_command("tick freeze");
    g.console_command("tick step 5");
    let mut late = join(&mut g, "Late", 2);
    step(&mut g);
    let updates = late.drain();
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::TickingState { frozen: true, .. }))
    );
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::TickingStep(5)))
    );
}

fn tag_answers(updates: &[ViewUpdate]) -> Vec<(i32, Option<composter_nbt::Tag>)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::TagQuery {
                transaction_id,
                tag,
            } => Some((*transaction_id, tag.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn operators_get_the_tags_of_blocks_and_entities_without_the_metadata() {
    let mut g = game(4, 4);
    let mut admin = loaded(&mut g, "Admin", 2);
    let mut guest = loaded(&mut g, "Guest", 2);
    g.console_command("setblock 1 66 1 minecraft:chest");
    g.console_command("setblock 3 66 1 minecraft:stone");
    step(&mut g);
    guest.drain();
    let chest = BlockPos::new(1, 66, 1);

    // Nothing is answered to a player without game master rights.
    guest.send(ClientAction::QueryBlockTag {
        transaction_id: 1,
        pos: chest,
    });
    step(&mut g);
    assert!(tag_answers(&guest.drain()).is_empty());

    op(&mut g, &mut admin);
    admin.send(ClientAction::QueryBlockTag {
        transaction_id: 7,
        pos: chest,
    });
    admin.send(ClientAction::QueryBlockTag {
        transaction_id: 8,
        pos: BlockPos::new(3, 66, 1),
    });
    step(&mut g);
    let answers = tag_answers(&admin.drain());
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0].0, 7);
    let Some(composter_nbt::Tag::Compound(chest_tag)) = &answers[0].1 else {
        panic!("a chest has block entity data: {:?}", answers[0].1);
    };
    for metadata in ["id", "x", "y", "z"] {
        assert!(chest_tag.get(metadata).is_none(), "{metadata} is metadata");
    }
    assert!(chest_tag.get("Items").is_some());
    // A block without a block entity is answered with an empty tag.
    assert_eq!(answers[1], (8, None));

    let own_id = player(&g, &admin).entity_id;
    admin.send(ClientAction::QueryEntityTag {
        transaction_id: 9,
        entity_id: own_id,
    });
    admin.send(ClientAction::QueryEntityTag {
        transaction_id: 10,
        entity_id: 987_654,
    });
    step(&mut g);
    let answers = tag_answers(&admin.drain());
    // The unknown entity is not answered at all.
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].0, 9);
    let Some(composter_nbt::Tag::Compound(entity_tag)) = &answers[0].1 else {
        panic!("the player has data");
    };
    assert!(entity_tag.get("id").is_none());
    assert!(entity_tag.get("Pos").is_some());
    assert!(entity_tag.get("Health").is_some());
}

#[test]
fn spectators_pick_entities_in_reach_to_look_through() {
    let mut g = game(4, 4);
    let mut spectator = loaded(&mut g, "Watcher", 2);
    let mut target = loaded(&mut g, "Target", 2);
    step(&mut g);
    step(&mut g);
    let target_id = player(&g, &target).entity_id;
    spectator.drain();
    target.drain();

    // Only spectators may.
    spectator.send(ClientAction::SpectatorAction(target_id));
    step(&mut g);
    assert!(
        !spectator
            .drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Camera(_)))
    );

    set_mode(&mut g, &spectator, GameMode::Spectator);
    spectator.drain();
    spectator.send(ClientAction::SpectatorAction(target_id));
    step(&mut g);
    assert!(
        spectator
            .drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Camera(Some(id)) if *id == target_id))
    );
    assert_eq!(player(&g, &spectator).camera, Some(target_id));

    // An entity out of reach is refused.
    let mut far = loaded(&mut g, "Far", 2);
    step(&mut g);
    let far_id = player(&g, &far).entity_id;
    far.drain();
    CoreApi::teleport(
        &mut g,
        far.uuid,
        Position {
            x: 12.0,
            y: 66.0,
            z: 12.0,
        },
        Rotation::default(),
    );
    step(&mut g);
    spectator.drain();
    spectator.send(ClientAction::SpectatorAction(far_id));
    step(&mut g);
    assert!(
        !spectator
            .drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Camera(Some(id)) if *id == far_id))
    );
}

#[test]
fn the_command_minecart_editor_needs_a_creative_operator() {
    let mut g = game(4, 4);
    let mut admin = loaded(&mut g, "Admin", 2);
    op(&mut g, &mut admin);
    let edit = || ClientAction::SetCommandMinecart {
        entity_id: 42,
        command: "say hi".into(),
        track_output: true,
    };
    admin.send(edit());
    step(&mut g);
    assert!(
        messages(&admin.drain())
            .iter()
            .any(|m| m == "Must be an opped player in creative mode")
    );
    set_mode(&mut g, &admin, GameMode::Creative);
    admin.drain();
    admin.send(edit());
    step(&mut g);
    // No command block minecart exists to change: nothing is said.
    assert!(messages(&admin.drain()).is_empty());
}

#[test]
fn damage_is_announced_with_its_type_and_the_entities_behind_it() {
    let mut g = game(4, 4);
    let mut victim = loaded(&mut g, "Victim", 2);
    let mut watcher = loaded(&mut g, "Watcher", 2);
    step(&mut g);
    step(&mut g);
    let victim_id = player(&g, &victim).entity_id;
    victim.drain();
    watcher.drain();

    CoreApi::damage(&mut g, victim.uuid, 2.0);
    let events = |updates: &[ViewUpdate]| {
        updates
            .iter()
            .filter_map(|u| match u {
                ViewUpdate::DamageEvent {
                    entity_id,
                    damage_type,
                    cause_id,
                    direct_id,
                    position,
                } => Some((*entity_id, *damage_type, *cause_id, *direct_id, *position)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let own = events(&victim.drain());
    assert_eq!(own, [(victim_id, "minecraft:generic", None, None, None)]);
    assert_eq!(events(&watcher.drain()), own);

    // A hit by a player names the attacker as cause and direct entity.
    let attacker_id = player(&g, &watcher).entity_id;
    for _ in 0..30 {
        step(&mut g);
    }
    victim.drain();
    g.damage_player(
        index_of(&g, &victim),
        DamageCause::Attack {
            attacker: watcher.uuid,
        },
        1.0,
    );
    assert_eq!(
        events(&victim.drain()),
        [(
            victim_id,
            "minecraft:player_attack",
            Some(attacker_id),
            Some(attacker_id),
            None
        )]
    );
}

#[test]
fn recipe_book_settings_are_kept_and_sent_before_the_entries() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "Reader", 2);
    c.send(ClientAction::RecipeBookSettings {
        book: 1,
        open: true,
        filtering: false,
    });
    c.send(ClientAction::RecipeBookSettings {
        book: 3,
        open: true,
        filtering: true,
    });
    // An unknown book is ignored.
    c.send(ClientAction::RecipeBookSettings {
        book: 9,
        open: true,
        filtering: true,
    });
    step(&mut g);
    assert_eq!(
        player(&g, &c).recipe_book.settings,
        [(false, false), (true, false), (false, false), (true, true)]
    );

    c.drain();
    g.send_initial_recipe_book(index_of(&g, &c));
    let updates = c.drain();
    let settings = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::RecipeBookSettings(_)))
        .expect("settings are sent");
    let add = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::RecipeBookAdd { initial: true, .. }))
        .expect("entries are sent");
    assert!(settings < add);
    assert!(matches!(
        updates[settings],
        ViewUpdate::RecipeBookSettings([
            (false, false),
            (true, false),
            (false, false),
            (true, true)
        ])
    ));
}

#[test]
fn furnace_tabs_preserve_filter_and_ignore_invalid_values() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "Furnace", 2);
    for (book, left_tab, layout) in [(2, 3, 2), (1, 5, 1), (1, 6, 2), (4, 1, 2), (3, 1, 3)] {
        c.send(ClientAction::FurnaceOptions { book, left_tab, layout, filtering: true });
    }
    step(&mut g);
    let book = &player(&g, &c).recipe_book;
    assert_eq!(book.furnace_tabs, [Some((5, 1)), Some((3, 2)), None]);
    assert_eq!(book.settings[1], (false, true));
    assert_eq!(book.settings[2], (true, true));
    c.drain();
    g.send_initial_recipe_book(index_of(&g, &c));
    assert!(c.drain().iter().any(|u| matches!(u,
        ViewUpdate::FurnaceOptions { book: 2, left_tab: 3, layout: 2, filtering: true }
    )));
}
