//! Block entities: the extra data some blocks carry besides their block state.

use crate::ItemStack;
use composter_nbt::{Compound, Tag};

/// Network NBT keeps arbitrary plugin values (including floating point bit patterns) comparable.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContainerMetadata(Vec<u8>);

impl ContainerMetadata {
    const KEYS: [&'static str; 2] = ["lock", "PublicBukkitValues"];

    pub fn capture(entry: &Compound) -> Self {
        let mut data = Compound::new();
        for key in Self::KEYS {
            if let Some(value) = entry.get(key) {
                data.insert(key, value.clone());
            }
        }
        let mut bytes = Vec::new();
        if !data.0.is_empty() {
            composter_nbt::write_network(&Tag::Compound(data), &mut bytes).expect("encodable container tags");
        }
        Self(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() {
            return Some(Self::default());
        }
        let mut input = bytes;
        let Tag::Compound(data) = composter_nbt::read_network(&mut input, Default::default()).ok()? else {
            return None;
        };
        input.is_empty().then(|| Self::capture(&data))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn tags(&self) -> Compound {
        if let Ok(Tag::Compound(data)) = composter_nbt::read_network(&mut self.bytes(), composter_nbt::Limits { max_bytes: self.0.len(), ..Default::default() }) {
            return data;
        }
        Compound::new()
    }

    pub fn apply(&self, entry: &mut Compound) {
        for key in Self::KEYS {
            entry.0.remove(key);
        }
        entry.0.extend(self.tags().0);
    }
}

/// Extra data of the block at one position. Which kind a block has follows from its block
/// state (`composter_data::blocks::block_entity_type`); a block entity never outlives its block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockEntity {
    /// The backing chunk store preserves a payload that cannot be copied to an item drop.
    Opaque,
    /// Banner layers or head profile and sound, with the tile's private plugin data.
    Decoration(crate::Decoration),
    /// Latched analog signal produced by a comparator.
    Comparator { output: u8 },
    /// A chest-like inventory (chest, trapped chest, barrel: 27 slots; dropper, dispenser: 9),
    /// row-major.
    Container {
        items: Vec<Option<ItemStack>>,
        /// Title shown instead of the default one.
        custom_name: Option<String>,
        /// A loot table not rolled yet (`LootTable` and `LootTableSeed`, seed 0 = unseeded). The
        /// contents are rolled when something first reads the container
        /// (`RandomizableContainer.unpackLootTable`).
        loot_table: Option<(String, i64)>,
        metadata: ContainerMetadata,
    },
    /// The input, fuel and result of one furnace family block, plus native timers.
    Furnace(Furnace),
    /// A hopper: 5 slots and the ticks left until its next transfer (`TransferCooldown`,
    /// `-1` when it never moved anything).
    Hopper {
        items: Vec<Option<ItemStack>>,
        custom_name: Option<String>,
        cooldown: i32,
    },
    /// A brewing stand (`BrewingStandBlockEntity`).
    BrewingStand(BrewingStand),
    /// A crafter (`CrafterBlockEntity`).
    Crafter(Crafter),
    /// An End gateway (`TheEndGatewayBlockEntity`).
    EndGateway(EndGateway),
    /// A sign or hanging sign (`SignBlockEntity`).
    Sign(Box<Sign>),
    /// A jukebox (`JukeboxBlockEntity`).
    Jukebox(Jukebox),
    /// A campfire or soul campfire (`CampfireBlockEntity`).
    Campfire(Campfire),
    /// A bell (`BellBlockEntity`); its ringing state is not stored.
    Bell,
    /// A chiseled bookshelf (`ChiseledBookShelfBlockEntity`).
    ChiseledBookshelf(ChiseledBookshelf),
    /// A lectern (`LecternBlockEntity`).
    Lectern(Lectern),
    /// A decorated pot (`DecoratedPotBlockEntity`).
    DecoratedPot(DecoratedPot),
    /// A beacon (`BeaconBlockEntity`).
    Beacon(Beacon),
    /// A conduit (`ConduitBlockEntity`).
    Conduit(Conduit),
    /// A command block of any of the three kinds (`CommandBlockEntity`).
    CommandBlock(Box<CommandBlock>),
    /// A monster spawner (`SpawnerBlockEntity`).
    Spawner(Box<Spawner>),
    /// A beehive or bee nest (`BeehiveBlockEntity`).
    Beehive(Beehive),
    /// A creaking heart (CreakingHeartBlockEntity).
    CreakingHeart(CreakingHeart),
    /// A trial spawner (`TrialSpawnerBlockEntity`).
    TrialSpawner(Box<TrialSpawner>),
    /// A vault (`VaultBlockEntity`).
    Vault(Box<Vault>),
    /// Suspicious sand or gravel (`BrushableBlockEntity`).
    Brushable(Brushable),
    /// A structure block (`StructureBlockEntity`).
    Structure(Box<StructureBlock>),
    /// A jigsaw block (`JigsawBlockEntity`).
    Jigsaw(Box<Jigsaw>),
}

impl BlockEntity {
    /// The items a block entity of these kinds drops when its block goes away
    /// (`preRemoveSideEffects` / `Containers.dropContents`). Containers with their own removal
    /// handling are not listed here.
    pub fn removal_drops(self) -> Option<Vec<ItemStack>> {
        match self {
            BlockEntity::Jukebox(j) => Some(j.record.into_iter().collect()),
            BlockEntity::Campfire(c) => Some(c.items.into_iter().flatten().collect()),
            BlockEntity::ChiseledBookshelf(b) => Some(b.items.into_iter().flatten().collect()),
            BlockEntity::Lectern(l) => Some(l.book.into_iter().collect()),
            BlockEntity::DecoratedPot(p) => Some(p.item.into_iter().collect()),
            _ => None,
        }
    }
}

/// An NBT text component (a string or a compound). `Eq` is asserted: a component holds no NaN.
#[derive(Debug, Clone, PartialEq)]
pub struct Component(pub composter_nbt::Tag);
impl Eq for Component {}

impl Component {
    pub fn plain(text: &str) -> Self {
        Component(composter_nbt::Tag::String(text.to_string()))
    }

    pub fn empty() -> Self {
        Self::plain("")
    }

    /// The plain text of the component: the string itself, or `text` of a compound plus its `extra`.
    pub fn text(&self) -> String {
        fn walk(tag: &composter_nbt::Tag, out: &mut String) {
            match tag {
                composter_nbt::Tag::String(s) => out.push_str(s),
                composter_nbt::Tag::Compound(c) => {
                    if let Some(s) = c.get_str("text") {
                        out.push_str(s);
                    }
                    if let Some(composter_nbt::Tag::List(extra)) = c.get("extra") {
                        for t in extra {
                            walk(t, out);
                        }
                    }
                }
                composter_nbt::Tag::List(list) => list.iter().for_each(|t| walk(t, out)),
                _ => {}
            }
        }
        let mut out = String::new();
        walk(&self.0, &mut out);
        out
    }

    /// `message.equals(CommonComponents.EMPTY) || contents instanceof PlainTextContents`
    pub fn is_plain_text(&self) -> bool {
        match &self.0 {
            composter_nbt::Tag::String(_) => true,
            composter_nbt::Tag::Compound(c) => {
                c.get_str("text").is_some()
                    || !["translate", "score", "selector", "keybind", "nbt"]
                        .iter()
                        .any(|k| c.get(k).is_some())
            }
            _ => false,
        }
    }

    /// The same style with new plain text (`Component.literal(text).setStyle(style)`).
    pub fn with_text(&self, text: &str) -> Self {
        match &self.0 {
            composter_nbt::Tag::Compound(c) => {
                let mut c = c.clone();
                c.0.remove("extra");
                c.insert("text", text);
                Component(composter_nbt::Tag::Compound(c))
            }
            _ => Self::plain(text),
        }
    }
}

/// `DyeColor` names by id.
pub const DYE_NAMES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// `DyeColor.getTextColor` by id (the sign text colours).
pub const DYE_TEXT_COLORS: [u32; 16] = [
    16777215, 16738335, 16711935, 10141901, 16776960, 12582656, 16738740, 8421504, 13882323, 65535,
    10494192, 255, 9127187, 65280, 16711680, 0,
];

/// One side of a sign (`SignText`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignText {
    pub messages: [Component; 4],
    /// `filtered_messages`; `None` when they equal `messages`.
    pub filtered: Option<[Component; 4]>,
    /// `DyeColor` id.
    pub color: u8,
    pub glowing: bool,
}

impl Default for SignText {
    fn default() -> Self {
        Self {
            messages: std::array::from_fn(|_| Component::empty()),
            filtered: None,
            color: 15,
            glowing: false,
        }
    }
}

impl SignText {
    /// `hasEditableText`: every line is empty or plain text.
    pub fn has_editable_text(&self) -> bool {
        self.messages.iter().all(Component::is_plain_text)
    }

    pub fn has_message(&self) -> bool {
        self.messages.iter().any(|m| !m.text().is_empty())
    }
}

/// `SignBlockEntity`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sign {
    pub front: SignText,
    pub back: SignText,
    pub waxed: bool,
    pub allow_op_features: bool,
    /// The player allowed to edit it right now (`playerWhoMayEdit`); never stored.
    pub editor: Option<uuid::Uuid>,
}

/// `JukeboxBlockEntity`: the disc and, while a song plays, the ticks since it started.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Jukebox {
    pub record: Option<ItemStack>,
    /// `ticks_since_song_started`; `Some` while a song plays.
    pub ticks_since_started: Option<i64>,
}

/// `CampfireBlockEntity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Campfire {
    pub items: Vec<Option<ItemStack>>,
    /// `CookingTimes`: ticks each item has cooked.
    pub progress: [i32; 4],
    /// `CookingTotalTimes`.
    pub total: [i32; 4],
}

impl Default for Campfire {
    fn default() -> Self {
        Self {
            items: vec![None; 4],
            progress: [0; 4],
            total: [0; 4],
        }
    }
}

/// `ChiseledBookShelfBlockEntity`: six book slots and the slot touched last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChiseledBookshelf {
    pub items: Vec<Option<ItemStack>>,
    /// `last_interacted_slot`, `-1` for none.
    pub last_interacted_slot: i32,
}

impl Default for ChiseledBookshelf {
    fn default() -> Self {
        Self {
            items: vec![None; 6],
            last_interacted_slot: -1,
        }
    }
}

/// `LecternBlockEntity`: the book and its page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lectern {
    pub book: Option<ItemStack>,
    pub page: i32,
}

/// `DecoratedPotBlockEntity`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DecoratedPot {
    /// `sherds` (`PotDecorations`: a compound with optional `back`, `left`, `right`, `front`
    /// item templates), kept as stored. `None` for the undecorated pot.
    pub sherds: Option<Component>,
    pub item: Option<ItemStack>,
    /// `LootTable` and `LootTableSeed` while the pot's contents are not rolled yet
    /// (`RandomizableContainer`); the item is empty then.
    pub loot_table: Option<(String, i64)>,
}
/// `TheEndGatewayBlockEntity`: `Age`, `exit_portal` and `ExactTeleport`; the teleport cooldown is
/// not stored.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EndGateway {
    pub age: i64,
    pub exit_portal: Option<[i32; 3]>,
    pub exact_teleport: bool,
}

/// A crafter (`CrafterBlockEntity`): a 3 x 3 grid whose slots can be disabled.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Crafter {
    /// The nine slots, row-major.
    pub items: Vec<Option<ItemStack>>,
    pub custom_name: Option<String>,
    /// Bit `n` set: slot `n` is disabled (`disabled_slots`).
    pub disabled: u16,
    /// Whether the crafter is powered (`triggered`).
    pub triggered: bool,
    /// Ticks until the `crafting` block state is cleared (`crafting_ticks_remaining`).
    pub crafting_ticks: i32,
}

impl Crafter {
    pub const SLOTS: usize = 9;

    pub fn new() -> Self {
        Self {
            items: vec![None; Self::SLOTS],
            ..Self::default()
        }
    }

    pub fn is_disabled(&self, slot: usize) -> bool {
        slot < Self::SLOTS && self.disabled >> slot & 1 == 1
    }
}

/// Slots 0..=2 hold the bottles, 3 the ingredient and 4 the blaze powder fuel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrewingStand {
    pub items: Vec<Option<ItemStack>>,
    pub custom_name: Option<String>,
    /// Ticks left of the current brew (`BrewTime`); 0 when idle.
    pub brew_time: u32,
    pub total_brew_time: u32,
    /// Remaining brews of the burning fuel (`Fuel`).
    pub fuel: u32,
    pub total_fuel: u32,
    /// Native float, stored as bits (`speed_multiplier`).
    pub speed_multiplier_bits: u32,
    /// Registry id of the ingredient the running brew started with.
    pub ingredient: Option<u32>,
}

impl Default for BrewingStand {
    fn default() -> Self {
        Self {
            items: vec![None; 5],
            custom_name: None,
            brew_time: 0,
            total_brew_time: 400,
            fuel: 0,
            total_fuel: 20,
            speed_multiplier_bits: 1.0_f32.to_bits(),
            ingredient: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Furnace {
    pub items: Vec<Option<ItemStack>>,
    pub custom_name: Option<String>,
    pub burn: u32,
    pub burn_total: u32,
    pub cook: u32,
    pub cook_total: u32,
    /// Native float, stored as bits so raw NBT values can be compared exactly.
    pub speed_multiplier_bits: u32,
    /// Smelts since the last time the result was taken (`recipesUsed`): cooking recipe id to
    /// count. They yield experience when a player takes the result or the furnace is broken.
    pub recipes_used: std::collections::BTreeMap<String, u32>,
}

impl Default for Furnace {
    fn default() -> Self {
        Self {
            items: vec![None; 3],
            custom_name: None,
            burn: 0,
            burn_total: 0,
            cook: 0,
            cook_total: 0,
            speed_multiplier_bits: 1.0_f32.to_bits(),
            recipes_used: Default::default(),
        }
    }
}

/// `BeaconBlockEntity`: the pyramid level and the two chosen effects. The beam scan and the
/// time of the next effect pulse are native and never stored.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Beacon {
    /// `Levels` (0 to 4); the client shows the beam only above 0.
    pub levels: i32,
    /// `primary_effect`, a mob effect id such as `minecraft:speed`.
    pub primary: Option<String>,
    /// `secondary_effect`.
    pub secondary: Option<String>,
}

/// `ConduitBlockEntity`: the mob it hunts (`Target`, a UUID as four ints). Activity and the
/// frame are recomputed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Conduit {
    pub target: Option<[i32; 4]>,
}

/// `CommandBlockEntity` with its `BaseCommandBlock`: the command, what it last returned and the
/// redstone bookkeeping of the three block kinds. Which kind it is follows from the block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandBlock {
    /// `Command`.
    pub command: String,
    /// `SuccessCount`: what a comparator reads.
    pub success_count: i32,
    /// `CustomName`; the name of the command source is `@` without it.
    pub custom_name: Option<Component>,
    /// `TrackOutput` (default true): whether `last_output` is recorded.
    pub track_output: bool,
    /// `LastOutput`, stored only while `track_output` is set.
    pub last_output: Option<Component>,
    /// `UpdateLastExecution` (default true).
    pub update_last_execution: bool,
    /// `LastExecution`: the game time of the last run, `-1` for none. A block never runs twice in
    /// one tick.
    pub last_execution: i64,
    /// `powered`.
    pub powered: bool,
    /// `conditionMet`.
    pub condition_met: bool,
    /// `auto` ("Always Active").
    pub auto: bool,
}

impl Default for CommandBlock {
    fn default() -> Self {
        Self {
            command: String::new(),
            success_count: 0,
            custom_name: None,
            track_output: true,
            last_output: None,
            update_last_execution: true,
            last_execution: -1,
            powered: false,
            condition_met: false,
            auto: false,
        }
    }
}

/// One entry of `SpawnPotentials`: a weight and a `SpawnData` compound
/// (`{entity: {id, ...}, custom_spawn_rules?, equipment?}`), kept as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct SpawnPotential {
    pub weight: i32,
    pub data: composter_nbt::Compound,
}
impl Eq for SpawnPotential {}

/// `SpawnerBlockEntity` with its `BaseSpawner`. The spin of the cage and the display entity
/// are client side only.
#[derive(Debug, Clone, PartialEq)]
pub struct Spawner {
    /// `Delay`: ticks until the next spawn attempt, `-1` to draw a new one.
    pub delay: i32,
    pub min_delay: i32,
    pub max_delay: i32,
    pub spawn_count: i32,
    pub max_nearby_entities: i32,
    pub required_player_range: i32,
    pub spawn_range: i32,
    /// `SpawnData` (the next spawn); `None` until the first tick creates it.
    pub spawn_data: Option<composter_nbt::Compound>,
    /// `SpawnPotentials`.
    pub spawn_potentials: Vec<SpawnPotential>,
}
impl Eq for Spawner {}

impl Default for Spawner {
    fn default() -> Self {
        Self {
            delay: 20,
            min_delay: 200,
            max_delay: 800,
            spawn_count: 4,
            max_nearby_entities: 6,
            required_player_range: 16,
            spawn_range: 4,
            spawn_data: None,
            spawn_potentials: Vec::new(),
        }
    }
}

impl Spawner {
    /// The id of the entity the spawner is set to spawn next (`SpawnData.entity.id`).
    pub fn entity_id(&self) -> Option<&str> {
        match self.spawn_data.as_ref()?.get("entity") {
            Some(composter_nbt::Tag::Compound(entity)) => entity.get_str("id"),
            _ => None,
        }
    }

    /// `BaseSpawner.setEntityId`: the next spawn becomes `id` (a fresh `SpawnData` when there is
    /// none yet); `SpawnPotentials` stay as they are.
    pub fn set_entity_id(&mut self, id: &str) {
        let data = self
            .spawn_data
            .get_or_insert_with(Spawner::default_spawn_data);
        let mut entity = match data.get("entity") {
            Some(composter_nbt::Tag::Compound(entity)) => entity.clone(),
            _ => composter_nbt::Compound::new(),
        };
        entity.insert("id", id);
        data.insert("entity", composter_nbt::Tag::Compound(entity));
    }

    /// `new SpawnData()`: no entity type until the spawner is configured.
    pub fn default_spawn_data() -> composter_nbt::Compound {
        composter_nbt::Compound::new().with("entity", composter_nbt::Tag::Compound(composter_nbt::Compound::new()))
    }
}

/// One bee stored in a hive (BeehiveBlockEntity.Occupant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiveBee {
    /// ntity_data: the bee's saved compound with its id (TypedEntityData).
    pub entity: Component,
    pub ticks_in_hive: i32,
    pub min_ticks_in_hive: i32,
}

/// BeehiveBlockEntity: the bees inside (ees) and the flower they remember (lower_pos).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Beehive {
    pub bees: Vec<HiveBee>,
    pub flower_pos: Option<[i32; 3]>,
}
/// `CreakingHeartBlockEntity`: the UUID of the creaking it protects (`creaking`, an int array).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CreakingHeart {
    pub creaking: Option<[i32; 4]>,
}

/// `TrialSpawnerBlockEntity` with its `TrialSpawner.FullConfig` and `TrialSpawnerStateData.Packed`.
///
/// A config is kept the way it is stored: `normal_config` and `ominous_config` are either an
/// identifier of the `trial_spawner` registry (a string, `minecraft:trial_chamber/melee/zombie/normal`)
/// or an inline config compound; `None` is `TrialSpawnerConfig.DEFAULT`. Players and mobs are UUIDs
/// as int arrays.
#[derive(Debug, Clone, PartialEq)]
pub struct TrialSpawner {
    pub normal_config: Option<Tag>,
    pub ominous_config: Option<Tag>,
    /// `target_cooldown_length` (default 36000).
    pub target_cooldown_length: i32,
    /// `required_player_range` (1..=128, default 14).
    pub required_player_range: i32,
    /// `registered_players`: the players that fight at this spawner, in the order they were found.
    pub detected_players: Vec<[i32; 4]>,
    /// `current_mobs`.
    pub current_mobs: Vec<[i32; 4]>,
    /// `cooldown_ends_at`: game time.
    pub cooldown_ends_at: i64,
    /// `next_mob_spawns_at`: game time.
    pub next_mob_spawns_at: i64,
    pub total_mobs_spawned: i32,
    /// `spawn_data` (`SpawnData`: `entity`, `custom_spawn_rules`, `equipment`).
    pub spawn_data: Option<Compound>,
    /// `ejecting_loot_table`.
    pub ejecting_loot_table: Option<String>,
}
impl Eq for TrialSpawner {}

impl Default for TrialSpawner {
    fn default() -> Self {
        Self {
            normal_config: None,
            ominous_config: None,
            target_cooldown_length: 36000,
            required_player_range: 14,
            detected_players: Vec::new(),
            current_mobs: Vec::new(),
            cooldown_ends_at: 0,
            next_mob_spawns_at: 0,
            total_mobs_spawned: 0,
            spawn_data: None,
            ejecting_loot_table: None,
        }
    }
}

impl TrialSpawner {
    /// `TrialSpawnerStateData.resetStatistics`.
    pub fn reset_statistics(&mut self) {
        self.detected_players.clear();
        self.total_mobs_spawned = 0;
        self.next_mob_spawns_at = 0;
        self.cooldown_ends_at = 0;
    }

    /// `TrialSpawnerStateData.reset`.
    pub fn reset(&mut self) {
        self.current_mobs.clear();
        self.spawn_data = None;
        self.reset_statistics();
    }
}

/// `VaultBlockEntity` with its `VaultConfig`, `VaultServerData` and `VaultSharedData`.
#[derive(Debug, Clone, PartialEq)]
pub struct Vault {
    /// `config.loot_table` (default `minecraft:chests/trial_chambers/reward`).
    pub loot_table: String,
    /// `config.activation_range` (default 4.0).
    pub activation_range: f64,
    /// `config.deactivation_range` (default 4.5).
    pub deactivation_range: f64,
    /// `config.key_item`: `None` when the vault has no key (it never opens).
    pub key_item: Option<ItemStack>,
    /// `config.override_loot_table_to_display`.
    pub display_loot_table: Option<String>,
    /// `server_data.rewarded_players`: oldest first, at most 128.
    pub rewarded_players: Vec<[i32; 4]>,
    /// `server_data.state_updating_resumes_at`: game time.
    pub state_updating_resumes_at: i64,
    /// `server_data.items_to_eject`: the next one is the last.
    pub items_to_eject: Vec<ItemStack>,
    /// `server_data.total_ejections_needed`.
    pub total_ejections_needed: i32,
    /// `shared_data.display_item`.
    pub display_item: Option<ItemStack>,
    /// `shared_data.connected_players`.
    pub connected_players: Vec<[i32; 4]>,
    /// `shared_data.connected_particles_range`.
    pub connected_particles_range: f64,
    /// `lastInsertFailTimestamp` (runtime only).
    pub last_insert_fail: i64,
}

impl Eq for Vault {}

/// `VaultServerData.MAX_REWARD_PLAYERS`.
pub const VAULT_MAX_REWARDED_PLAYERS: usize = 128;

impl Vault {
    /// The ranges of `VaultConfig.DEFAULT`.
    pub const DEFAULT_ACTIVATION_RANGE: f64 = 4.0;
    pub const DEFAULT_DEACTIVATION_RANGE: f64 = 4.5;
    pub const DEFAULT_LOOT_TABLE: &'static str = "minecraft:chests/trial_chambers/reward";

    /// A vault with `VaultConfig.DEFAULT` (`key_item` is the trial key, which the caller names).
    pub fn new(key_item: Option<ItemStack>) -> Self {
        Self {
            loot_table: Self::DEFAULT_LOOT_TABLE.to_owned(),
            activation_range: Self::DEFAULT_ACTIVATION_RANGE,
            deactivation_range: Self::DEFAULT_DEACTIVATION_RANGE,
            key_item,
            display_loot_table: None,
            rewarded_players: Vec::new(),
            state_updating_resumes_at: 0,
            items_to_eject: Vec::new(),
            total_ejections_needed: 0,
            display_item: None,
            connected_players: Vec::new(),
            connected_particles_range: Self::DEFAULT_DEACTIVATION_RANGE,
            last_insert_fail: 0,
        }
    }

    /// `VaultServerData.addToRewardedPlayers`.
    pub fn add_rewarded(&mut self, uuid: [i32; 4]) {
        if !self.rewarded_players.contains(&uuid) {
            self.rewarded_players.push(uuid);
        }
        if self.rewarded_players.len() > VAULT_MAX_REWARDED_PLAYERS {
            self.rewarded_players.remove(0);
        }
    }
}

/// `BrushableBlockEntity`: the loot table not rolled yet (`LootTable`, `LootTableSeed`) or the item it
/// hides (`item`). The brushing progress is runtime state and never saved.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Brushable {
    pub loot_table: Option<(String, i64)>,
    pub item: Option<ItemStack>,
    pub brush_count: i32,
    pub brush_count_resets_at: i64,
    pub cooldown_ends_at: i64,
    /// `Direction.get3DDataValue` of the face first brushed.
    pub hit_direction: Option<u8>,
}

/// `StructureMode`, in ordinal order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructureMode {
    Save,
    Load,
    Corner,
    Data,
}

impl StructureMode {
    pub fn from_ordinal(n: i32) -> Option<Self> {
        Some(match n {
            0 => Self::Save,
            1 => Self::Load,
            2 => Self::Corner,
            3 => Self::Data,
            _ => return None,
        })
    }
    pub fn ordinal(self) -> i32 {
        self as i32
    }
    /// Serialized name (`StructureMode.getSerializedName`, also the block state value).
    pub fn name(self) -> &'static str {
        ["save", "load", "corner", "data"][self as usize]
    }
    /// The upper case enum constant `StructureMode.LEGACY_CODEC` writes.
    pub fn legacy_name(self) -> &'static str {
        ["SAVE", "LOAD", "CORNER", "DATA"][self as usize]
    }
    pub fn from_legacy_name(name: &str) -> Option<Self> {
        (0..4)
            .filter_map(Self::from_ordinal)
            .find(|m| m.legacy_name() == name)
    }
}

/// `Rotation`, in ordinal order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlockRotation {
    #[default]
    None,
    Clockwise90,
    Clockwise180,
    CounterClockwise90,
}

impl BlockRotation {
    pub fn from_ordinal(n: i32) -> Self {
        match n.rem_euclid(4) {
            0 => Self::None,
            1 => Self::Clockwise90,
            2 => Self::Clockwise180,
            _ => Self::CounterClockwise90,
        }
    }
    pub fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn legacy_name(self) -> &'static str {
        [
            "NONE",
            "CLOCKWISE_90",
            "CLOCKWISE_180",
            "COUNTERCLOCKWISE_90",
        ][self as usize]
    }
    pub fn from_legacy_name(name: &str) -> Option<Self> {
        (0..4)
            .map(Self::from_ordinal)
            .find(|r| r.legacy_name() == name)
    }
}

/// `Mirror`, in ordinal order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlockMirror {
    #[default]
    None,
    LeftRight,
    FrontBack,
}

impl BlockMirror {
    pub fn from_ordinal(n: i32) -> Option<Self> {
        Some(match n {
            0 => Self::None,
            1 => Self::LeftRight,
            2 => Self::FrontBack,
            _ => return None,
        })
    }
    pub fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn legacy_name(self) -> &'static str {
        ["NONE", "LEFT_RIGHT", "FRONT_BACK"][self as usize]
    }
    pub fn from_legacy_name(name: &str) -> Option<Self> {
        (0..3)
            .filter_map(Self::from_ordinal)
            .find(|m| m.legacy_name() == name)
    }
}

/// `StructureBlockEntity`. The structure name is the text as entered; it is "set" only when
/// it parses as a valid identifier (see the core).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructureBlock {
    pub name: String,
    pub author: String,
    pub metadata: String,
    pub offset: [i32; 3],
    pub size: [i32; 3],
    pub rotation: BlockRotation,
    pub mirror: BlockMirror,
    pub mode: StructureMode,
    pub ignore_entities: bool,
    pub strict: bool,
    pub powered: bool,
    pub show_air: bool,
    pub show_bounding_box: bool,
    /// Native float bits (`1.0` by default).
    pub integrity_bits: u32,
    pub seed: i64,
}

impl StructureBlock {
    pub fn new(mode: StructureMode) -> Self {
        Self {
            name: String::new(),
            author: String::new(),
            metadata: String::new(),
            offset: [0, 1, 0],
            size: [0, 0, 0],
            rotation: BlockRotation::None,
            mirror: BlockMirror::None,
            mode,
            ignore_entities: true,
            strict: false,
            powered: false,
            show_air: false,
            show_bounding_box: true,
            integrity_bits: 1.0_f32.to_bits(),
            seed: 0,
        }
    }
    pub fn integrity(&self) -> f32 {
        f32::from_bits(self.integrity_bits)
    }
    pub fn set_integrity(&mut self, value: f32) {
        self.integrity_bits = value.to_bits();
    }
}

/// `JigsawBlockEntity.JointType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JigsawJoint {
    Rollable,
    Aligned,
}

impl JigsawJoint {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rollable => "rollable",
            Self::Aligned => "aligned",
        }
    }
    /// `JointType.CODEC.byName(name, ALIGNED)` as the packet does it.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "rollable" => Some(Self::Rollable),
            "aligned" => Some(Self::Aligned),
            _ => None,
        }
    }
}

/// `JigsawBlockEntity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jigsaw {
    pub name: String,
    pub target: String,
    pub pool: String,
    pub joint: JigsawJoint,
    pub final_state: String,
    pub placement_priority: i32,
    pub selection_priority: i32,
}

impl Default for Jigsaw {
    fn default() -> Self {
        Self {
            name: "minecraft:empty".into(),
            target: "minecraft:empty".into(),
            pool: "minecraft:empty".into(),
            joint: JigsawJoint::Rollable,
            final_state: "minecraft:air".into(),
            placement_priority: 0,
            selection_priority: 0,
        }
    }
}
