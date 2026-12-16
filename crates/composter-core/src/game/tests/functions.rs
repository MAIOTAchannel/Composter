//! Data pack functions: parsing, macros, `/function`, `/return`, `/schedule`, `/datapack`,
//! the load and tick tags and the command limits.

use super::*;
use crate::game::functions::parse_function;

fn op_client(g: &mut Game, name: &str) -> Client {
    let mut c = loaded(g, name, 2);
    CoreApi::set_op(g, c.uuid, name, true);
    c.drain();
    c
}

fn run(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn said(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    c.drain();
    run(g, c, line);
    messages(&c.drain())
}

fn score(g: &Game, holder: &str, objective: &str) -> Option<i32> {
    g.world.scoreboard.score(holder, objective).map(|s| s.value)
}

/// A game with an operator and the objective `n`.
fn setup() -> (Game, Client) {
    let mut g = game(4, 4);
    let a = op_client(&mut g, "admin");
    run(&mut g, &a, "scoreboard objectives add n dummy");
    (g, a)
}

fn add(g: &mut Game, id: &str, text: &str) {
    g.funcs.insert(id, text).expect("parses");
}

#[test]
fn parsing_skips_comments_joins_continuations_and_rejects_slashes() {
    let f = parse_function("# comment\n\n  say hi  \nsay a \\\n  b\n").unwrap();
    assert_eq!(f.lines.len(), 2);
    assert!(
        parse_function("/say hi")
            .unwrap_err()
            .contains("preceding forwards slash")
    );
    assert!(
        parse_function("say a \\")
            .unwrap_err()
            .contains("continuation")
    );
    assert!(
        parse_function("$say hi")
            .unwrap_err()
            .contains("No variables")
    );
    assert!(
        parse_function("$say $(a")
            .unwrap_err()
            .contains("Unterminated")
    );
    assert!(
        parse_function("$say $(a b)")
            .unwrap_err()
            .contains("Invalid macro variable name")
    );
    assert!(parse_function("$say $(a) $(b)").unwrap().is_macro());
}

#[test]
fn a_function_runs_its_lines_silently_and_the_issuer_hears_only_the_start() {
    let (mut g, mut a) = setup();
    add(
        &mut g,
        "t:a",
        "scoreboard players add x n 1\nscoreboard players add x n 2\n",
    );
    let text = said(&mut g, &mut a, "function t:a");
    assert_eq!(text, ["Running function t:a"]);
    assert_eq!(score(&g, "x", "n"), Some(3));
    assert_eq!(
        said(&mut g, &mut a, "function t:nope"),
        ["Unknown function t:nope"]
    );
}

#[test]
fn return_ends_the_function_and_reports_the_value() {
    let (mut g, mut a) = setup();
    add(
        &mut g,
        "t:r",
        "scoreboard players add x n 1\nreturn 7\nscoreboard players add x n 10\n",
    );
    let text = said(&mut g, &mut a, "function t:r");
    assert_eq!(text, ["Running function t:r", "Function t:r returned 7"]);
    assert_eq!(score(&g, "x", "n"), Some(1));
    // Under `execute`, a return inside the function ends that function only.
    add(&mut g, "t:inner", "return 3");
    add(
        &mut g,
        "t:outer",
        "execute store result score y n run function t:inner\nscoreboard players add z n 1",
    );
    run(&mut g, &a, "function t:outer");
    assert_eq!(score(&g, "z", "n"), Some(1));
}

#[test]
fn return_run_and_fail_set_the_result() {
    let (mut g, mut a) = setup();
    add(&mut g, "t:f", "return fail");
    add(&mut g, "t:rr", "return run scoreboard players add q n 4");
    assert_eq!(
        said(&mut g, &mut a, "function t:f"),
        ["Running function t:f"]
    );
    let text = said(&mut g, &mut a, "function t:rr");
    assert_eq!(text, ["Running function t:rr", "Function t:rr returned 4"]);
}

#[test]
fn macros_take_their_arguments_from_a_compound_or_a_data_source() {
    let (mut g, mut a) = setup();
    add(&mut g, "t:m", "$scoreboard players add $(who) n $(amount)");
    run(&mut g, &a, "function t:m {who:\"p1\",amount:5}");
    assert_eq!(score(&g, "p1", "n"), Some(5));
    run(
        &mut g,
        &a,
        "data merge storage t:args {who:\"p2\",amount:2.5d,inner:{who:\"p3\",amount:9L}}",
    );
    // 2.5d is written without a suffix and is no integer: the line fails, nothing is added.
    run(&mut g, &a, "function t:m with storage t:args inner");
    assert_eq!(score(&g, "p3", "n"), Some(9));
    assert_eq!(
        said(&mut g, &mut a, "function t:m"),
        [
            "Running function t:m",
            "Failed to instantiate function t:m: Missing arguments to function t:m"
        ]
    );
    let text = said(&mut g, &mut a, "function t:m {who:\"p\"}");
    assert_eq!(
        text.last().unwrap(),
        "Failed to instantiate function t:m: Missing argument amount to function t:m"
    );
}

#[test]
fn a_function_that_calls_itself_loops_without_nesting() {
    let (mut g, a) = setup();
    add(
        &mut g,
        "t:loop",
        "scoreboard players add x n 1\nexecute if score x n matches ..999 run function t:loop",
    );
    run(&mut g, &a, "function t:loop");
    assert_eq!(score(&g, "x", "n"), Some(1000));
    // The direct form loops the same way.
    add(
        &mut g,
        "t:loop2",
        "scoreboard players add y n 1\nexecute if score y n matches ..1999 run function t:loop2",
    );
    run(&mut g, &a, "function t:loop2");
    assert_eq!(score(&g, "y", "n"), Some(2000));
}

#[test]
fn max_command_sequence_length_stops_a_runaway_function() {
    let (mut g, mut a) = setup();
    run(&mut g, &a, "gamerule max_command_sequence_length 50");
    add(
        &mut g,
        "t:inf",
        "scoreboard players add x n 1\nfunction t:inf",
    );
    run(&mut g, &a, "function t:inf");
    let n = score(&g, "x", "n").unwrap();
    assert!((20..=50).contains(&n), "{n}");
    let _ = said(&mut g, &mut a, "say done");
}

#[test]
fn execute_runs_a_function_as_each_selected_entity() {
    let (mut g, a) = setup();
    let _b = loaded(&mut g, "bob", 2);
    add(&mut g, "t:each", "scoreboard players add @s n 1");
    run(&mut g, &a, "execute as @a run function t:each");
    assert_eq!(score(&g, "admin", "n"), Some(1));
    assert_eq!(score(&g, "bob", "n"), Some(1));
}

#[test]
fn tags_group_functions_and_follow_references() {
    let (mut g, mut a) = setup();
    add(&mut g, "t:one", "scoreboard players add x n 1");
    add(&mut g, "t:two", "scoreboard players add x n 10");
    g.funcs.insert_tag("t:inner", &["t:two"], false);
    g.funcs
        .insert_tag("t:all", &["t:one", "#t:inner", "t:one"], false);
    let text = said(&mut g, &mut a, "function #t:all");
    assert_eq!(text, ["Running functions t:one, t:two, t:one"]);
    assert_eq!(score(&g, "x", "n"), Some(12));
    assert_eq!(
        said(&mut g, &mut a, "function #t:nope"),
        ["Can't find any functions for name t:nope"]
    );
}

#[test]
fn schedule_runs_the_function_later_and_clear_removes_it() {
    let (mut g, mut a) = setup();
    add(&mut g, "t:later", "scoreboard players add x n 1");
    let text = said(&mut g, &mut a, "schedule function t:later 5t");
    assert_eq!(text.len(), 1);
    assert!(
        text[0].starts_with("Scheduled function 't:later' in 5 tick(s) at gametime "),
        "{text:?}"
    );
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(score(&g, "x", "n"), None);
    for _ in 0..4 {
        step(&mut g);
    }
    assert_eq!(score(&g, "x", "n"), Some(1));
    // `replace` keeps one entry, `append` adds another.
    run(&mut g, &a, "schedule function t:later 100t");
    run(&mut g, &a, "schedule function t:later 200t replace");
    assert_eq!(g.funcs.scheduled.len(), 1);
    run(&mut g, &a, "schedule function t:later 300t append");
    assert_eq!(g.funcs.scheduled.len(), 2);
    assert_eq!(
        said(&mut g, &mut a, "schedule clear t:later"),
        ["Removed 2 schedule(s) with ID t:later"]
    );
    assert_eq!(
        said(&mut g, &mut a, "schedule clear t:later"),
        ["No schedules with ID t:later"]
    );
    assert_eq!(
        said(&mut g, &mut a, "schedule function t:later 0t"),
        ["Can't schedule for current tick"]
    );
    add(&mut g, "t:mac", "$say $(a)");
    assert_eq!(
        said(&mut g, &mut a, "schedule function t:mac 1t"),
        ["Can't schedule a macro"]
    );
}

#[test]
fn the_tick_and_load_tags_run_on_their_schedule() {
    let (mut g, mut a) = setup();
    add(&mut g, "t:tick", "scoreboard players add x n 1");
    add(&mut g, "t:load", "scoreboard players add l n 1");
    g.funcs.insert_tag("minecraft:tick", &["t:tick"], false);
    g.funcs.insert_tag("minecraft:load", &["t:load"], false);
    let before = score(&g, "x", "n").unwrap_or(0);
    for _ in 0..5 {
        step(&mut g);
    }
    assert_eq!(score(&g, "x", "n").unwrap_or(0) - before, 5);
    g.run_load_functions();
    assert_eq!(score(&g, "l", "n"), Some(1));
    assert!(said(&mut g, &mut a, "reload").contains(&"Reloading!".to_owned()));
}

#[test]
fn world_data_packs_are_read_from_the_datapacks_directory() {
    let dir = std::env::temp_dir().join(format!("composter-datapacks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let pack = dir.join("demo");
    std::fs::create_dir_all(pack.join("data/demo/function/sub")).unwrap();
    std::fs::create_dir_all(pack.join("data/minecraft/tags/function")).unwrap();
    std::fs::write(
        pack.join("pack.mcmeta"),
        "{\"pack\":{\"description\":\"d\"}}",
    )
    .unwrap();
    std::fs::write(
        pack.join("data/demo/function/sub/count.mcfunction"),
        "scoreboard players add x n 1\n",
    )
    .unwrap();
    std::fs::write(
        pack.join("data/minecraft/tags/function/tick.json"),
        "{\"values\":[\"demo:sub/count\"]}",
    )
    .unwrap();
    let mut cfg = config(4, 4);
    cfg.datapack_dir = Some(dir.clone());
    let mut g = game_with(
        cfg,
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let mut a = op_client(&mut g, "admin");
    run(&mut g, &a, "scoreboard objectives add n dummy");
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(score(&g, "x", "n").unwrap() >= 3);
    assert_eq!(
        said(&mut g, &mut a, "datapack list enabled"),
        ["There are 2 data pack(s) enabled: [vanilla (built-in)], [file/demo (world)]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "datapack disable \"file/demo\""),
        ["Disabling data pack file/demo"]
    );
    assert_eq!(
        said(&mut g, &mut a, "datapack disable \"file/demo\""),
        ["Pack 'file/demo' is not enabled!"]
    );
    assert_eq!(
        said(&mut g, &mut a, "datapack list available"),
        ["There are 1 data pack(s) available: [file/demo (world)]"]
    );
    let frozen = score(&g, "x", "n");
    step(&mut g);
    assert_eq!(score(&g, "x", "n"), frozen);
    assert_eq!(
        said(&mut g, &mut a, "datapack enable \"file/demo\""),
        ["Enabling data pack file/demo"]
    );
    assert_eq!(
        said(&mut g, &mut a, "datapack enable nope"),
        ["Unknown data pack 'nope'"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_advancement_function_reward_runs_as_the_player() {
    let (mut g, a) = setup();
    add(&mut g, "t:reward", "scoreboard players add @s n 5");
    let i = g.player_index(a.uuid).unwrap();
    g.run_reward_function(i, "t:reward");
    assert_eq!(score(&g, "admin", "n"), Some(5));
}

fn game_with_datapacks(dir: &std::path::Path) -> Game {
    let mut cfg = config(4, 4);
    cfg.datapack_dir = Some(dir.to_path_buf());
    game_with(cfg, Arc::new(FlatGenerator), Box::new(NullStorage), Box::new(NullStateStorage))
}

#[test]
fn zip_data_packs_are_read_like_folders() {
    let dir = std::env::temp_dir().join(format!("composter-zip-datapacks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let files = [
        ("pack.mcmeta", "{\"pack\":{\"description\":\"zipped\",\"pack_format\":80}}"),
        ("data/demo/function/hello.mcfunction", "say hello\n"),
        ("data/minecraft/tags/function/load.json", "{\"values\":[\"demo:hello\"]}"),
    ];
    std::fs::write(dir.join("zipped.zip"), crate::game::functions::zip::build(&files, true)).unwrap();
    std::fs::write(dir.join("stored.zip"), crate::game::functions::zip::build(&files[..2], false)).unwrap();
    // A zip without `pack.mcmeta` at its root is no pack, and neither is a damaged one.
    std::fs::write(
        dir.join("nested.zip"),
        crate::game::functions::zip::build(&[("inner/pack.mcmeta", "{}")], false),
    )
    .unwrap();
    std::fs::write(dir.join("broken.zip"), b"PK nothing").unwrap();
    let mut g = game_with_datapacks(&dir);
    let ids: Vec<&str> = g.funcs.packs.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["vanilla", "file/stored.zip", "file/zipped.zip"]);
    assert!(g.funcs.functions.contains_key("demo:hello"));
    assert!(
        g.funcs.errors.iter().any(|e| e.contains("file/broken.zip")),
        "a zip that cannot be read is reported: {:?}",
        g.funcs.errors
    );
    assert_eq!(g.funcs.resolve_tag("minecraft:load").unwrap(), ["demo:hello"]);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "datapack list enabled"),
        ["There are 3 data pack(s) enabled: [vanilla (built-in)], [file/stored.zip (world)], [file/zipped.zip (world)]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "datapack disable \"file/zipped.zip\""),
        ["Disabling data pack file/zipped.zip"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_function_with_a_bad_command_is_reported_and_left_out_when_the_pack_loads() {
    let dir = std::env::temp_dir().join(format!("composter-validate-datapacks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let pack = dir.join("check");
    std::fs::create_dir_all(pack.join("data/demo/function")).unwrap();
    std::fs::write(pack.join("pack.mcmeta"), "{\"pack\":{\"description\":\"d\"}}").unwrap();
    let write = |name: &str, text: &str| {
        std::fs::write(pack.join(format!("data/demo/function/{name}.mcfunction")), text).unwrap();
    };
    write("good", "# fine\nsay hi\nexecute as @a run say $(not_a_macro_here)\n");
    write("macro", "$say $(who)\n");
    write("incomplete", "say hi\nscoreboard players\n");
    write("unknown", "\nfrobnicate now\n");
    write("operator", "stop\n");
    write("argument", "give @s minecraft:stone abc\n");
    let g = game_with_datapacks(&dir);
    let mut loaded: Vec<&str> = g.funcs.functions.keys().map(String::as_str).collect();
    loaded.sort_unstable();
    assert_eq!(loaded, ["demo:good", "demo:macro"]);
    let errors = g.funcs.errors.join("\n");
    assert!(
        errors.contains(
            "Failed to load function demo:incomplete: Whilst parsing command on line 2: \
             Unknown or incomplete command. See below for error at position 18: ...rd players<--[HERE]"
        ),
        "{errors}"
    );
    assert!(errors.contains("demo:unknown: Whilst parsing command on line 2: Unknown or incomplete command"), "{errors}");
    assert!(errors.contains("demo:operator: Whilst parsing command on line 1"), "{errors}");
    assert!(errors.contains("demo:argument: Whilst parsing command on line 1"), "{errors}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_function_file_with_an_invalid_id_is_ignored_with_a_warning() {
    let dir = std::env::temp_dir().join(format!("composter-badid-datapacks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let pack = dir.join("ids");
    std::fs::create_dir_all(pack.join("data/demo/function")).unwrap();
    std::fs::write(pack.join("pack.mcmeta"), "{\"pack\":{\"description\":\"d\"}}").unwrap();
    for name in ["ok", "Upper", "with space"] {
        std::fs::write(pack.join(format!("data/demo/function/{name}.mcfunction")), "say hi\n").unwrap();
    }
    let g = game_with_datapacks(&dir);
    let loaded: Vec<&str> = g.funcs.functions.keys().map(String::as_str).collect();
    assert_eq!(loaded, ["demo:ok"]);
    let errors = g.funcs.errors.join("\n");
    assert!(errors.contains("Invalid path in pack: demo:Upper, ignoring"), "{errors}");
    assert!(errors.contains("Invalid path in pack: demo:with space, ignoring"), "{errors}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_self_rescheduling_function_does_not_write_the_level_every_tick() {
    let (mut g, a) = setup();
    add(&mut g, "t:again", "schedule function t:again 1t");
    run(&mut g, &a, "schedule function t:again 1t");
    let before = g.world.age;
    for _ in 0..20 {
        step(&mut g);
    }
    assert!(g.world.age >= before + 20);
    assert_eq!(g.funcs.scheduled.len(), 1);
}

#[test]
fn scheduled_tags_resolve_at_fire_time_and_do_not_match_plain_function_ids() {
    let (mut g, mut a) = setup();
    let start = g.world.age;
    let text = said(&mut g, &mut a, "schedule function #t:late 5t");
    assert_eq!(text, [format!("Scheduled tag 't:late' in 5 tick(s) at gametime {}", start + 5)]);
    assert_eq!(said(&mut g, &mut a, "schedule clear t:late"), ["No schedules with ID t:late"]);
    add(&mut g, "t:created", "scoreboard players add changed n 1");
    g.funcs.insert_tag("t:late", &["t:created"], false);
    for _ in 0..6 {
        step(&mut g);
    }
    assert_eq!(score(&g, "changed", "n"), Some(1));
    assert!(g.funcs.scheduled.is_empty());
    run(&mut g, &a, "schedule function #t:late 4t");
    run(&mut g, &a, "schedule function #t:late 3t append");
    assert_eq!(g.funcs.scheduled.len(), 1);
    run(&mut g, &a, "schedule function #t:late 5t append");
    assert_eq!(g.funcs.scheduled.len(), 2);
    run(&mut g, &a, "schedule function #t:late 3t replace");
    assert_eq!(g.funcs.scheduled.len(), 1);
}

#[test]
fn function_conditions_use_nonzero_results_and_no_fork_for_empty_tags() {
    let (mut g, a) = setup();
    add(&mut g, "t:neg", "return -7");
    add(&mut g, "t:zero", "return 0");
    for command in [
        "execute if function t:neg run scoreboard players add hit n 1",
        "execute unless function t:zero run scoreboard players add hit n 1",
        "execute unless function #t:absent run scoreboard players add hit n 10",
        "execute if function #t:absent run scoreboard players add hit n 100",
        "execute unless function t:missing run scoreboard players add hit n 1000",
    ] {
        run(&mut g, &a, command);
    }
    assert_eq!(score(&g, "hit", "n"), Some(2));
}
