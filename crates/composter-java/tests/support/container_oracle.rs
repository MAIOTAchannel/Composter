//! Container click oracle driver (observation only): replays `docs/parity/interactions/container-scenarios.tsv`
//! through real Java clients and writes the resulting slots, carried stack, drops and level.
//! Enabled by `COMPOSTER_AUDIT_SCENARIOS` (input) and `COMPOSTER_AUDIT_CONTAINERS` (output); otherwise a no-op.

use super::*;

/// (block state of the menu block, whether the box slots are filled through `/item replace block`)
fn menu_block(menu: &str) -> Option<(&'static str, bool)> {
    Some(match menu {
        "inventory" => return None,
        "crafting" => ("crafting_table", false),
        "chest" => ("barrel[facing=up]", true),
        "double_chest" => ("chest[facing=north,type=left]", true),
        "shulker" => ("blue_shulker_box", true),
        "hopper" => ("hopper[facing=down]", true),
        "dispenser" => ("dispenser[facing=up]", true),
        "furnace" => ("furnace[facing=north]", true),
        "blast_furnace" => ("blast_furnace[facing=north]", true),
        "smoker" => ("smoker[facing=north]", true),
        "brewing" => ("brewing_stand", true),
        "enchanting" => ("enchanting_table", false),
        "anvil" => ("anvil[facing=north]", false),
        "grindstone" => ("grindstone[face=floor,facing=north]", false),
        "stonecutter" => ("stonecutter[facing=north]", false),
        "loom" => ("loom[facing=north]", false),
        "cartography" => ("cartography_table", false),
        "smithing" => ("smithing_table", false),
        "beacon" => ("beacon", false),
        "crafter" => ("crafter[orientation=north_up]", true),
        "lectern" => ("lectern[facing=north,has_book=false]", false),
        // opened by using a villager summoned with the trades of ContainerOracle.offers()
        "merchant" => ("villager", false),
        _ => panic!("unknown menu {menu}"),
    })
}

/// First player slot of the menu and the number of box slots that precede it.
fn inventory_start(menu: &str) -> i32 {
    match menu {
        "inventory" => 9,
        "crafting" => 10,
        "chest" | "shulker" => 27,
        "double_chest" => 54,
        "hopper" => 5,
        "dispenser" | "crafter" => 9,
        "furnace" | "blast_furnace" | "smoker" | "anvil" | "grindstone" | "cartography" => 3,
        "brewing" => 5,
        "enchanting" | "stonecutter" => 2,
        "loom" | "smithing" => 4,
        "beacon" | "lectern" => 1,
        "merchant" => 3,
        _ => panic!("unknown menu {menu}"),
    }
}

/// Slot name of `/item replace entity` for a player slot of the menu.
fn player_slot_name(menu: &str, slot: i32) -> Option<String> {
    if menu == "inventory" {
        match slot {
            5 => return Some("armor.head".into()),
            6 => return Some("armor.chest".into()),
            7 => return Some("armor.legs".into()),
            8 => return Some("armor.feet".into()),
            45 => return Some("weapon.offhand".into()),
            _ => {}
        }
    }
    let rel = slot - inventory_start(menu);
    match rel {
        0..=26 => Some(format!("inventory.{rel}")),
        27..=35 => Some(format!("hotbar.{}", rel - 27)),
        _ => None,
    }
}

struct Scenario {
    id: String,
    menu: String,
    mode: String,
    fill: Vec<(i32, String)>,
    prep: String,
    clicks: String,
}

fn item_command(item: &str) -> String {
    // item*count[@damage] -> "minecraft:item[damage=n] count"
    let (spec, damage) = match item.split_once('@') {
        Some((spec, damage)) => (spec, Some(damage)),
        None => (item, None),
    };
    let (name, count) = spec.split_once('*').unwrap();
    match damage {
        Some(damage) => format!("minecraft:{name}[damage={damage}] {count}"),
        None => format!("minecraft:{name} {count}"),
    }
}

struct Shard {
    server: TestServer,
    client: Client,
    open: Option<i32>,
    last_content: Option<play_out::ContainerSetContent>,
    drops: HashMap<i32, (String, i32)>,
    /// Item entities of earlier scenarios; merges and updates of those are not drops of this one.
    stale: HashSet<i32>,
    level: String,
    /// The scenario opens a villager's trade window (button clicks select a trade).
    merchant: bool,
    /// The villager summoned for the scenario.
    villager: Option<i32>,
    /// The server closed the window on its own.
    closed: bool,
}

const POS: (i32, i32, i32) = (2, -60, 0);

impl Shard {
    async fn new() -> Self {
        let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
        let (client, _) = Client::enter(server.addr, "Audit").await;
        assert!(server.core.console_command("tick rate 250".into()));
        Self {
            server,
            client,
            open: None,
            last_content: None,
            drops: HashMap::new(),
            stale: HashSet::new(),
            level: String::new(),
            merchant: false,
            villager: None,
            closed: false,
        }
    }

    /// A console command (no chat spam throttle). Applied at the start of the next tick.
    async fn command(&mut self, command: String) {
        while !self.server.core.console_command(command.clone()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn absorb(&mut self, event: &Ev) {
        match event {
            Ev::ContainerContent(content) if Some(content.container_id) == self.open => {
                self.last_content = Some(content.clone());
            }
            Ev::EntityData(data) => {
                for (_, value) in &data.items {
                    if let play_out::EntityDataValue::ItemStack(Some(stack)) = value {
                        let name = composter_data::items::name(stack.item as u32)
                            .unwrap_or("?")
                            .trim_start_matches("minecraft:")
                            .to_owned();
                        if !self.stale.contains(&data.entity_id) {
                            self.drops.insert(data.entity_id, (name, stack.count));
                        }
                    }
                }
            }
            Ev::AddEntity(added) => {
                if Some(added.entity_type) == composter_data::entities::id("minecraft:villager").map(|v| v as i32) {
                    self.villager = Some(added.entity_id);
                }
                self.stale.remove(&added.entity_id);
            }
            Ev::RemoveEntities(ids) => {
                for id in ids {
                    self.drops.remove(id);
                }
            }
            Ev::TakeItem(take) => {
                self.drops.remove(&take.item_id);
            }
            Ev::Experience(level) => self.level = level.to_string(),
            Ev::Disconnect(reason) => panic!("disconnected: {reason}"),
            Ev::OpenScreen(screen) => self.open = Some(screen.container_id),
            Ev::ContainerClose(id) if Some(*id) == self.open => {}
            _ => {}
        }
    }

    /// One acknowledged round trip: console commands and earlier packets are done afterwards.
    async fn ack(&mut self) {
        let sequence = self.client.dig(play::player_action::ABORT_DESTROY_BLOCK, 2, -61, 0).await;
        loop {
            let event = self.client.next_event().await.expect("connection closed at an ack");
            if let Ev::KeepAlive(id) = event {
                self.client.send(&play_in::KeepAlive { id }).await;
            }
            self.absorb(&event);
            if matches!(event, Ev::Ack(s) if s == sequence) {
                return;
            }
        }
    }

    /// Everything sent so far is processed, including coalesced resyncs, drops and the level.
    async fn settle(&mut self) {
        self.ack().await;
        self.noop_sync().await;
        self.ack().await;
        self.ack().await;
    }

    /// A click that changes nothing: the frontend answers every container click with a full resync.
    async fn noop_sync(&mut self) {
        if let Some(id) = self.open {
            self.click(id, -1, 0, "P").await;
            self.wait_content().await;
        }
    }

    async fn wait_content(&mut self) {
        let open = self.open;
        loop {
            let event = self.client.next_event().await.expect("connection closed waiting for content");
            if let Ev::KeepAlive(id) = event {
                self.client.send(&play_in::KeepAlive { id }).await;
            }
            self.absorb(&event);
            if matches!(&event, Ev::ContainerContent(c) if Some(c.container_id) == open) {
                return;
            }
            if matches!(&event, Ev::ContainerClose(id) if Some(*id) == open) {
                // The server closed the window (a taken lectern book): nothing is left in it.
                self.closed = true;
                self.last_content = None;
                return;
            }
        }
    }

    async fn click(&mut self, container: i32, slot: i32, button: i32, mode: &str) {
        let mode = match mode {
            "P" => play::container_input::PICKUP,
            "Q" => play::container_input::QUICK_MOVE,
            "S" => play::container_input::SWAP,
            "C" => play::container_input::CLONE,
            "T" => play::container_input::THROW,
            "K" => play::container_input::QUICK_CRAFT,
            "A" => play::container_input::PICKUP_ALL,
            other => panic!("unknown click {other}"),
        };
        self.client
            .send(&play_in::ContainerClick {
                container_id: container,
                state_id: 0,
                slot_num: slot as i16,
                button_num: button as i8,
                mode,
                changed_slots: vec![],
                carried_item: None,
            })
            .await;
    }

    /// Each click waits for its own resync, so the next one is translated against the result.
    async fn apply(&mut self, container: i32, clicks: &str) {
        if clicks == "-" {
            return;
        }
        for click in clicks.split(';') {
            let mut parts = click.split(':');
            let kind = parts.next().unwrap();
            let slot: i32 = parts.next().unwrap().parse().unwrap();
            let button: i32 = parts.next().unwrap().parse().unwrap();
            if kind == "B" {
                if self.merchant {
                    self.client.send(&play_in::SelectTrade { item: button }).await;
                } else {
                    self.client
                        .send(&play_in::ContainerButtonClick {
                            container_id: container,
                            button_id: button,
                        })
                        .await;
                }
                self.ack().await;
                self.noop_sync().await;
            } else {
                self.click(container, slot, button, kind).await;
                self.wait_content().await;
            }
        }
    }

    fn state(&self) -> String {
        let Some(content) = &self.last_content else {
            if self.closed {
                return "-".into();
            }
            return "NO_CONTENT".into();
        };
        let mut cells = Vec::new();
        for (index, item) in content.items.iter().enumerate() {
            if let Some(stack) = item {
                cells.push(format!("{index}:{}", show(stack)));
            }
        }
        if cells.is_empty() {
            "-".into()
        } else {
            cells.join(",")
        }
    }

    fn carried(&self) -> String {
        match self.last_content.as_ref().and_then(|c| c.carried_item.as_ref()) {
            Some(stack) => show(stack),
            None => "-".into(),
        }
    }

    fn dropped(&self) -> String {
        let mut list: Vec<String> = self
            .drops
            .values()
            .map(|(name, count)| format!("{name}*{count}"))
            .collect();
        list.sort();
        if list.is_empty() {
            "-".into()
        } else {
            list.join(",")
        }
    }

    async fn run(&mut self, scenario: &Scenario) -> String {
        let (x, y, z) = POS;
        if let Some(id) = self.open.take().filter(|id| *id != 0) {
            self.client
                .send(&play_in::ContainerClose { container_id: id })
                .await;
        }
        self.merchant = scenario.menu == "merchant";
        self.villager = None;
        self.closed = false;
        self.stale.extend(self.drops.keys().copied());
        self.drops.clear();
        self.last_content = None;
        self.command(format!("gamemode {} Audit", scenario.mode)).await;
        self.command("clear Audit".into()).await;
        self.command("xp set Audit 30 levels".into()).await;
        let block = menu_block(&scenario.menu);
        if scenario.menu == "merchant" {
            self.command("kill @e[type=minecraft:villager]".into()).await;
            let offers = concat!(
                "{buy:{id:\"minecraft:emerald\",count:1},sell:{id:\"minecraft:bread\",count:6},maxUses:12,xp:1,priceMultiplier:0.05f},",
                "{buy:{id:\"minecraft:paper\",count:24},sell:{id:\"minecraft:emerald\",count:1},maxUses:16,xp:1,priceMultiplier:0.05f},",
                "{buy:{id:\"minecraft:emerald\",count:3},buyB:{id:\"minecraft:coal\",count:2},sell:{id:\"minecraft:diamond_pickaxe\",count:1},maxUses:3,xp:5,priceMultiplier:0.2f},",
                "{buy:{id:\"minecraft:emerald\",count:1},buyB:{id:\"minecraft:glass_bottle\",count:1},sell:{id:\"minecraft:experience_bottle\",count:1},maxUses:4,xp:1,priceMultiplier:0.05f}"
            );
            self.command(format!(
                "summon minecraft:villager {x}.5 {y} {}.5 {{VillagerData:{{profession:\"minecraft:librarian\",level:1,type:\"minecraft:plains\"}},Offers:{{Recipes:[{offers}]}}}}",
                z + 1
            ))
            .await;
        } else if let Some((state, _)) = block {
            self.command(format!("setblock {x} {y} {z} minecraft:air")).await;
            self.command(format!("setblock {} {y} {z} minecraft:air", x + 1))
                .await;
            self.command(format!("setblock {x} {y} {z} minecraft:{state}"))
                .await;
            if scenario.menu == "double_chest" {
                self.command(format!(
                    "setblock {} {y} {z} minecraft:chest[facing=north,type=right]",
                    x + 1
                ))
                .await;
            }
        }
        self.ack().await;
        if block.is_some_and(|(_, via)| via) {
            // The block entity exists now: fill it before the menu snapshots its contents.
            for (slot, item) in &scenario.fill {
                if !(*slot >= inventory_start(&scenario.menu)) {
                    // A double chest lists its right half (x + 1) first.
                    let (bx, local) = match (scenario.menu.as_str(), *slot) {
                        ("double_chest", 0..=26) => (x + 1, *slot),
                        ("double_chest", _) => (x, *slot - 27),
                        _ => (x, *slot),
                    };
                    self.command(format!(
                        "item replace block {bx} {y} {z} container.{local} with {}",
                        item_command(item)
                    ))
                    .await;
                }
            }
            self.ack().await;
        }
        let mut container = 0;
        if scenario.menu == "merchant" {
            let Some(id) = self.villager.take() else {
                return format!("{}\tNO_MENU\tNO_MENU\t-\t-\t-", scenario.id);
            };
            // A villager busy with something else may not take the first use.
            for _ in 0..3 {
                self.client
                    .send(&play_in::Interact {
                        entity_id: id,
                        hand: play::hand::MAIN_HAND,
                        x: 0.0,
                        y: 0.8,
                        z: 0.0,
                        secondary: false,
                    })
                    .await;
                self.ack().await;
                if self.open.is_none() {
                    self.ack().await;
                }
                if self.open.is_some() {
                    break;
                }
            }
            container = match self.open {
                Some(id) => id,
                None => return format!("{}\tNO_MENU\tNO_MENU\t-\t-\t-", scenario.id),
            };
        } else if block.is_some() {
            if scenario.menu == "lectern" {
                // The book goes on the lectern from the hand; the next use opens its menu.
                if let Some((_, item)) = scenario.fill.first() {
                    self.command(format!("item replace entity Audit hotbar.0 with {}", item_command(item)))
                        .await;
                    self.ack().await;
                    let seq = self.client.place(x, y, z, i32::from(play::direction::UP)).await;
                    let _ = self.client.until_ack(seq).await;
                    self.command("clear Audit".into()).await;
                    self.ack().await;
                }
            }
            let seq = self.client.place(x, y, z, i32::from(play::direction::UP)).await;
            let events = self.client.until_ack(seq).await;
            for event in &events {
                self.absorb(event);
            }
            if self.open.is_none() {
                self.ack().await;
            }
            container = match self.open {
                Some(id) => id,
                None => return format!("{}\tNO_MENU\tNO_MENU\t-\t-\t-", scenario.id),
            };
        } else {
            self.open = Some(0);
        }
        let inv = inventory_start(&scenario.menu);
        let via_block = block.is_some_and(|(_, via)| via);
        let is_player = |slot: i32| {
            (slot >= inv && slot < inv + 36) || (scenario.menu == "inventory" && matches!(slot, 5..=8 | 45))
        };
        let mut staged = Vec::new();
        for (slot, item) in &scenario.fill {
            if is_player(*slot) {
                continue;
            }
            if via_block || scenario.menu == "lectern" {
                // already placed before the menu was opened
            } else {
                // Stage the stack in a hotbar slot; it is carried into the box slot below.
                let hotbar = staged.len();
                self.command(format!(
                    "item replace entity Audit hotbar.{hotbar} with {}",
                    item_command(item)
                ))
                .await;
                staged.push((hotbar as i32, *slot));
            }
        }
        if !staged.is_empty() {
            self.ack().await;
            self.noop_sync().await;
            for (hotbar, slot) in staged {
                // Carry it into the slot and return what does not fit.
                for target in [inv + 27 + hotbar, slot, inv + 27 + hotbar] {
                    self.click(container, target, 0, "P").await;
                    self.wait_content().await;
                }
            }
        }
        for (slot, item) in &scenario.fill {
            if let Some(name) = player_slot_name(&scenario.menu, *slot)
                && is_player(*slot)
            {
                self.command(format!(
                    "item replace entity Audit {name} with {}",
                    item_command(item)
                ))
                .await;
            }
        }
        self.ack().await;
        self.noop_sync().await;
        self.apply(container, &scenario.prep).await;
        self.settle().await;
        let setup = self.state();
        self.merchant = scenario.menu == "merchant";
        self.villager = None;
        self.closed = false;
        self.stale.extend(self.drops.keys().copied());
        self.drops.clear();
        self.apply(container, &scenario.clicks).await;
        self.settle().await;
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            scenario.id,
            setup,
            self.state(),
            self.carried(),
            self.dropped(),
            self.level
        )
    }
}

fn show(stack: &play::ItemStack) -> String {
    let name = composter_data::items::name(stack.item as u32)
        .unwrap_or("?")
        .trim_start_matches("minecraft:");
    if stack.damage > 0 {
        format!("{name}*{}@{}", stack.count, stack.damage)
    } else {
        format!("{name}*{}", stack.count)
    }
}

fn parse(text: &str) -> Vec<Scenario> {
    text.lines()
        .skip(1)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            Scenario {
                id: f[0].into(),
                menu: f[1].into(),
                mode: f[2].into(),
                fill: if f[3] == "-" {
                    vec![]
                } else {
                    f[3].split(';')
                        .map(|cell| {
                            let (slot, item) = cell.split_once('=').unwrap();
                            (slot.parse().unwrap(), item.to_owned())
                        })
                        .collect()
                },
                prep: f[4].into(),
                clicks: f[5].into(),
            }
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn container_oracle() {
    let (Ok(input), Ok(output)) = (
        std::env::var("COMPOSTER_AUDIT_SCENARIOS"),
        std::env::var("COMPOSTER_AUDIT_CONTAINERS"),
    ) else {
        return;
    };
    let scenarios = parse(&std::fs::read_to_string(input).unwrap());
    let shards: usize = std::env::var("COMPOSTER_AUDIT_SHARDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8);
    let limit: usize = std::env::var("COMPOSTER_AUDIT_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(usize::MAX);
    let scenarios = Arc::new(scenarios);
    let rows = Arc::new(std::sync::Mutex::new(Vec::<(usize, String)>::new()));
    let mut tasks = Vec::new();
    for shard in 0..shards {
        let scenarios = scenarios.clone();
        let rows = rows.clone();
        tasks.push(tokio::spawn(async move {
            let mut next = shard;
            let mut retried = usize::MAX;
            while next < scenarios.len().min(limit) {
                let progress = Arc::new(std::sync::atomic::AtomicUsize::new(next));
                let work = tokio::spawn(shard_work(
                    scenarios.clone(),
                    rows.clone(),
                    progress.clone(),
                    next,
                    shards,
                    limit,
                ));
                match work.await {
                    Ok(()) => break,
                    Err(_) => {
                        // The connection died in this scenario: record it and start a fresh server.
                        let failed = progress.load(std::sync::atomic::Ordering::SeqCst);
                        if retried != failed {
                            // Once more on a fresh server before calling it a failure.
                            retried = failed;
                            next = failed;
                            continue;
                        }
                        eprintln!("disconnect in {}", scenarios[failed].id);
                        rows.lock().unwrap().push((
                            failed,
                            format!("{}\tDISCONNECT\tDISCONNECT\t-\t-\t-", scenarios[failed].id),
                        ));
                        next = failed + shards;
                    }
                }
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    let mut rows = rows.lock().unwrap().clone();
    rows.sort();
    let mut text = String::from("id\tsetup_state\tstate\tcarried\tdrops\tlevel\n");
    for (_, row) in rows {
        text.push_str(&row);
        text.push('\n');
    }
    std::fs::write(output, text).unwrap();
}

async fn shard_work(
    scenarios: Arc<Vec<Scenario>>,
    rows: Arc<std::sync::Mutex<Vec<(usize, String)>>>,
    progress: Arc<std::sync::atomic::AtomicUsize>,
    start: usize,
    step: usize,
    limit: usize,
) {
    let mut harness = Shard::new().await;
    let mut index = start;
    while index < scenarios.len().min(limit) {
        progress.store(index, std::sync::atomic::Ordering::SeqCst);
        let scenario = &scenarios[index];
        let row = tokio::time::timeout(Duration::from_secs(8), harness.run(scenario))
            .await
            .unwrap_or_else(|_| {
                eprintln!("timeout in {}", scenario.id);
                format!("{}\tTIMEOUT\tTIMEOUT\t-\t-\t-", scenario.id)
            });
        rows.lock().unwrap().push((index, row));
        index += step;
    }
    harness.server.stop().await;
}
