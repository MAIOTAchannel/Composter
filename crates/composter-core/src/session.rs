//! Contract between the game core and the network frontends (Java / Bedrock).
//!
//! A frontend finishes its own handshake and authentication, then sends a
//! [`JoinRequest`] to the core. The core answers with a [`PlayerConnection`]:
//! the frontend pushes [`ClientAction`]s and receives [`ViewUpdate`]s.
//!
//! Rules:
//! - Everything here is edition-agnostic. Positions, angles, block states and items use
//!   the Java Edition representation; a frontend converts at its own edge.
//! - Protocol-only concepts (keep-alive, teleport confirmation IDs, compression,
//!   encryption, packet IDs, window IDs, container state IDs, stack network IDs) stay inside
//!   the frontend and never appear here.
//! - The core decides *what* a player sees (which chunks, which entities) and owns every
//!   piece of game state, including inventories. A frontend only converts the format. Where a
//!   client predicts the outcome of its own action (block changes, inventory clicks), the
//!   frontend uses the [`ClientAction::Sync`] barrier to learn the true outcome and corrects
//!   the client.
//! - Sends from the core never block the tick thread: both channels are bounded
//!   ([`UPDATES_CAPACITY`], [`ACTIONS_CAPACITY`]) and each side uses `try_send`. A full queue
//!   means the peer is not keeping up: the core removes a player whose update queue is full, and
//!   a frontend disconnects a client whose action queue is full.
//! - Text (`String`) is plain text that may contain legacy formatting codes (`§` followed by a
//!   code character). A frontend converts them to its own rich-text form.

use std::sync::Arc;

pub use composter_world::Dimension;
use composter_world::{BlockPos, BlockState, Chunk, ChunkPos};
pub use composter_world::{
    EffectInstance, Enchantment, Face, GameMode, ItemMeta, ItemStack, Position, Rotation,
};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

/// Capacity of the core-to-frontend update queue. Large enough for a full view swap at the
/// maximum view distance (32): 65 x 65 chunk unloads plus as many loads, with room to spare.
pub const UPDATES_CAPACITY: usize = 16384;
/// Capacity of the frontend-to-core action queue. The core handles at most 256 actions per
/// player per tick, so a client that fills this is far ahead of what it can be served.
pub const ACTIONS_CAPACITY: usize = 1024;

/// Number of hotbar slots; inventory slots `0..HOTBAR_SLOTS` are the hotbar.
pub const HOTBAR_SLOTS: u8 = 9;
/// First slot after the main inventory (hotbar `0..=8`, storage `9..=35`).
pub const MAIN_INVENTORY_SLOTS: u8 = 36;
/// Armor slots, in the order of Bukkit's `PlayerInventory` indices.
pub const FEET_SLOT: u8 = 36;
pub const LEGS_SLOT: u8 = 37;
pub const CHEST_SLOT: u8 = 38;
/// Largest form definition (bytes of JSON) the core hands to a client.
pub const MAX_FORM_JSON: usize = 1 << 20;
pub const HEAD_SLOT: u8 = 39;
/// The off hand.
pub const OFFHAND_SLOT: u8 = 40;
/// Number of player inventory slots: `0..=8` hotbar, `9..=35` storage, `36..=39` armor
/// (feet, legs, chest, head), `40` off hand. The numbering equals Bukkit's `PlayerInventory`.
/// Frontends convert these to their own window slot numbers.
pub const INVENTORY_SLOTS: u8 = 41;
/// Crafting grid slots of the player's own inventory (2 x 2, row-major).
pub const PLAYER_CRAFT_SLOTS: u8 = 4;
/// Crafting grid slots of a crafting table (3 x 3, row-major).
pub const TABLE_CRAFT_SLOTS: u8 = 9;
/// A player's full health and food level.
pub const MAX_HEALTH: f32 = 20.0;
pub const MAX_FOOD: u8 = 20;
/// The seven visible Java skin layers, also used for players without a Java preference.
pub const ALL_SKIN_PARTS: u8 = 0x7f;
/// The hat layer is also shown on the head icon in the Java player list.
pub const SKIN_PART_HAT: u8 = 0x40;

/// What a client reports about a pushed resource pack (the Java `resource_pack` action; the
/// order and names are those of Bukkit's `PlayerResourcePackStatusEvent.Status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourcePackStatus {
    SuccessfullyLoaded,
    Declined,
    FailedDownload,
    Accepted,
    Downloaded,
    InvalidUrl,
    FailedReload,
    Discarded,
}

impl ResourcePackStatus {
    /// The protocol id of the action.
    pub fn from_id(id: i32) -> Option<Self> {
        Some(match id {
            0 => Self::SuccessfullyLoaded,
            1 => Self::Declined,
            2 => Self::FailedDownload,
            3 => Self::Accepted,
            4 => Self::Downloaded,
            5 => Self::InvalidUrl,
            6 => Self::FailedReload,
            7 => Self::Discarded,
            _ => return None,
        })
    }

    pub fn id(self) -> i32 {
        self as i32
    }
}

/// What a `set_structure_block` request asks the server to do besides storing the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructureAction {
    /// Only store the settings.
    UpdateData,
    SaveArea,
    /// Bedrock saves a session template without writing a file.
    SaveToMemory,
    LoadArea,
    ScanArea,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PetAppearance {
    pub variant: &'static str,
    pub tamed: bool,
    pub sitting: bool,
    pub collar: u8,
}

/// The structure editor reads from the template repository or the selected
/// world volume. No mode in this request writes either one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureRead {
    Query,
    ExportSaved { include_entities: bool },
    ExportArea { size: [i32; 3], offset: [i32; 3], include_entities: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructureSnapshot {
    pub size: [i32; 3],
    pub origin: [i32; 3],
    /// None for a dimensions-only query. Absent coordinates are structure void.
    pub blocks: Option<Vec<([i32; 3], BlockState)>>,
    /// Typed actors keyed by template-relative position, never raw Java NBT.
    pub actors: std::collections::BTreeMap<[i32; 3], composter_world::BlockEntity>,
}

/// A `set_structure_block` request (values already clamped like the packet decoder does).
#[derive(Debug, Clone, PartialEq)]
pub struct StructureBlockEdit {
    pub pos: BlockPos,
    pub action: StructureAction,
    pub mode: composter_world::StructureMode,
    pub name: String,
    pub offset: [i32; 3],
    pub size: [i32; 3],
    pub mirror: composter_world::BlockMirror,
    pub rotation: composter_world::BlockRotation,
    pub metadata: String,
    pub integrity: f32,
    pub seed: i64,
    pub ignore_entities: bool,
    pub show_air: bool,
    pub show_bounding_box: bool,
    pub strict: bool,
}

/// A `set_jigsaw_block` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JigsawBlockEdit {
    pub pos: BlockPos,
    pub name: String,
    pub target: String,
    pub pool: String,
    pub final_state: String,
    pub joint: composter_world::JigsawJoint,
    pub selection_priority: i32,
    pub placement_priority: i32,
}

/// Which client family a player is connected with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edition {
    Java,
    Bedrock,
}

/// A signed profile property (for example `textures`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileProperty {
    pub name: String,
    pub value: String,
    pub signature: Option<String>,
}

/// A player skin in an edition-neutral form, for viewers of the *other* edition.
///
/// A Java frontend shows Java players through [`PlayerProfile::properties`] (the signed
/// `textures` property) and cannot show this at all (the client only accepts Mojang-signed
/// textures). The skin bridge supplies a signed texture property when available. A Bedrock frontend
/// shows this image for every player that has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skin {
    /// Humanoid skin dimensions (64 x 32, 64 x 64 or 128 x 128 pixels).
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, RGBA, row-major.
    pub rgba: Vec<u8>,
    /// The slim-armed ("Alex") model instead of the classic one.
    pub slim: bool,
}

/// Identity of a player as established by the frontend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerProfile {
    pub uuid: Uuid,
    pub name: String,
    pub edition: Edition,
    pub properties: Vec<ProfileProperty>,
    /// See [`Skin`]. `None`: the default skin.
    pub skin: Option<Arc<Skin>>,
    /// Validated native Bedrock appearance for same-edition viewers (including geometry and capes).
    pub bedrock_skin: Option<Arc<[u8]>>,
    /// Visible skin layers for Java clients. Use [`ALL_SKIN_PARTS`] without a preference.
    pub skin_parts: u8,
}

/// Velocity in blocks per tick.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Velocity {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hand {
    Main,
    Off,
}

/// Where an entity shows an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EquipmentSlot {
    MainHand,
    OffHand,
    Feet,
    Legs,
    Chest,
    Head,
    /// The body armor slot of an animal: horse armor, a llama carpet, wolf armor.
    Body,
    /// The saddle slot of a mount.
    Saddle,
}

/// A place an item stack can be, from one player's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    /// The stack carried on the mouse cursor while a window is open.
    Cursor,
    /// A player inventory slot, `0..INVENTORY_SLOTS`.
    Inventory(u8),
    /// A crafting grid slot, row-major: `0..PLAYER_CRAFT_SLOTS` while no crafting table is open,
    /// `0..TABLE_CRAFT_SLOTS` while one is.
    Craft(u8),
    /// The crafting result. Never a destination; taken from with [`ClientAction::Craft`].
    CraftResult,
    /// A slot of the open [`ContainerKind::Generic`] container, `0..rows * 9`.
    Container(u8),
}

/// The kind of window the core opened for a player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerKind {
    /// A chest-like grid of `rows` x 9 slots (`rows` in `1..=6`), addressed as
    /// [`Slot::Container`].
    Generic {
        rows: u8,
    },
    ShulkerBox {
        facing: Face,
    },
    /// Three slots for the input, fuel and result of a furnace family block.
    Furnace(FurnaceKind),
    /// A crafting table: the crafting grid becomes 3 x 3 while it is open.
    CraftingTable,
    /// Five slots of a hopper, addressed as [`Slot::Container`].
    Hopper,
    /// A dropper: 3 x 3 slots, addressed as [`Slot::Container`].
    Dropper,
    /// A dispenser: 3 x 3 slots, addressed as [`Slot::Container`].
    Dispenser,
    /// A crafter: 3 x 3 slots, addressed as [`Slot::Container`]; slot 9 is the result shown
    /// (display only). A disabled slot takes no item; the data slots (`0..9` disabled, 9
    /// triggered) come as [`ViewUpdate::MenuData`] and a toggle arrives as
    /// [`ClientAction::CrafterSlotState`].
    Crafter,
    /// A brewing stand: bottles in slots 0..=2, the ingredient in 3 and the fuel in 4,
    /// addressed as [`Slot::Container`].
    BrewingStand,
    /// An enchanting table: the item (0) and the lapis lazuli (1), addressed as
    /// [`Slot::Container`]. The offers come as [`ViewUpdate::EnchantOptions`].
    Enchanting,
    /// An anvil: two inputs (0, 1) and the result (2). The cost comes as
    /// [`ViewUpdate::AnvilCost`]; the rename text is sent as [`ClientAction::RenameItem`].
    Anvil,
    /// A grindstone: two inputs (0, 1) and the result (2).
    Grindstone,
    /// A stonecutter: the input (0) and the result (1). The recipe list is the client's own
    /// (the stonecutter recipes of the recipe packet); the picked recipe comes as
    /// [`ClientAction::MenuButton`] and its index is confirmed as [`ViewUpdate::StationData`].
    Stonecutter,
    /// A loom: banner (0), dye (1), pattern item (2) and the result (3). The picked pattern
    /// comes as [`ClientAction::MenuButton`] (an index into the selectable patterns).
    Loom,
    /// A cartography table: the map (0), the additional item (1) and the result (2).
    Cartography,
    /// A smithing table: template (0), base item (1), addition (2) and the result (3).
    /// [`ViewUpdate::StationData`] carries the "recipe error" flag.
    Smithing,
    /// A villager or wandering trader screen: two payment slots (0, 1) and the result (2). The
    /// offers come as [`ViewUpdate::MerchantOffers`]; the chosen offer is sent as
    /// [`ClientAction::SelectTrade`].
    Merchant,
    /// A lectern (Java only): the book (0, display only). The page is data slot 0
    /// ([`ViewUpdate::StationData`]); the buttons arrive as [`ClientAction::MenuButton`]
    /// (1 previous page, 2 next page, 3 take the book, `100 + n` page `n`).
    Lectern,
    /// A beacon: the payment (0). The data slots (levels, primary, secondary effect, each
    /// effect as registry id plus one, 0 for none) come as [`ViewUpdate::MenuData`]; the
    /// choice arrives as [`ClientAction::SetBeacon`].
    Beacon,
    /// The inventory screen of a tamed horse, donkey, mule or llama (Java
    /// `HorseInventoryMenu`): the saddle (0), the body armor (1) and `columns * 3` chest slots
    /// (`2..`), all addressed as [`Slot::Container`]. `mob` is the entity id of the mount;
    /// `saddle` and `armor` say whether those slots are active (`llama`: the armor slot takes
    /// carpets).
    Mount {
        mob: i32,
        columns: u8,
        llama: bool,
        saddle: bool,
        armor: bool,
    },
}

/// One offer of a merchant as the client shows it (`MerchantOffer`).
#[derive(Debug, Clone, PartialEq)]
pub struct TradeOffer {
    /// The first payment with the price adjustments applied (`getCostA`).
    pub cost_a: ItemStack,
    /// The first payment before the adjustments (`getBaseCostA`).
    pub base_cost_a: ItemStack,
    pub cost_b: Option<ItemStack>,
    pub result: ItemStack,
    pub uses: i32,
    pub max_uses: i32,
    pub reward_exp: bool,
    pub special_price_diff: i32,
    pub demand: i32,
    pub price_multiplier: f32,
    pub xp: i32,
}

/// What a merchant window shows besides the offers.
#[derive(Debug, Clone, PartialEq)]
pub struct MerchantInfo {
    /// The entity id of the villager or wandering trader.
    pub mob: i32,
    pub offers: Vec<TradeOffer>,
    /// Villager level, 1..=5 (a wandering trader counts as 1).
    pub level: i32,
    pub xp: i32,
    /// Whether the level progress bar is shown (villagers, not the wandering trader).
    pub show_progress: bool,
    /// Whether the merchant restocks (shows the restock hint).
    pub can_restock: bool,
}

/// One of the three offers of an enchanting table menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnchantOption {
    /// Levels the offer costs (0: no offer).
    pub cost: i32,
    /// The enchantment hinted at (registry id), `-1` for none.
    pub enchantment: i32,
    /// The level of the hinted enchantment, `-1` for none.
    pub level: i32,
}

impl ContainerKind {
    /// The number of [`Slot::Container`] slots of the window, `None` for a crafting table.
    pub fn container_slots(self) -> Option<usize> {
        match self {
            Self::Generic { rows } => Some(usize::from(rows) * 9),
            Self::ShulkerBox { .. } => Some(27),
            Self::Furnace(_) => Some(3),
            Self::Hopper => Some(5),
            Self::Dropper | Self::Dispenser | Self::Crafter => Some(9),
            Self::Enchanting => Some(2),
            Self::Lectern | Self::Beacon => Some(1),
            Self::Anvil | Self::Grindstone | Self::Merchant | Self::Cartography => Some(3),
            Self::Stonecutter => Some(2),
            Self::Loom | Self::Smithing => Some(4),
            Self::BrewingStand => Some(5),
            Self::Mount { columns, .. } => Some(2 + usize::from(columns) * 3),
            Self::CraftingTable => None,
        }
    }

    /// The [`Slot::Container`] index of the result slot of a station window (`None` for a
    /// window without one). A result is only ever taken whole.
    pub fn result_slot(self) -> Option<u8> {
        match self {
            Self::Anvil | Self::Grindstone | Self::Merchant | Self::Cartography => Some(2),
            Self::Stonecutter => Some(1),
            Self::Loom | Self::Smithing => Some(3),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FurnaceKind {
    Furnace,
    Smoker,
    BlastFurnace,
}

impl FurnaceKind {
    pub fn recipe_kind(self) -> composter_data::recipes::CookingKind {
        use composter_data::recipes::CookingKind;
        match self {
            Self::Furnace => CookingKind::Smelting,
            Self::Smoker => CookingKind::Smoking,
            Self::BlastFurnace => CookingKind::Blasting,
        }
    }
}

/// Sent by a frontend once a client is authenticated and ready to enter the world.
#[derive(Debug)]
pub struct JoinRequest {
    pub profile: PlayerProfile,
    /// View distance requested by the client, in chunks. The core clamps it.
    pub view_distance: u8,
    /// The address the client connected from (the forwarded one behind a verified proxy), when the frontend knows it.
    pub address: Option<std::net::IpAddr>,
    pub reply: oneshot::Sender<Result<PlayerConnection, JoinError>>,
}

/// The chat type of a `DisguisedChat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisguisedKind {
    /// `/say`: `[name] message`.
    Say,
    /// `/me`: `* name message`.
    Emote,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JoinError {
    #[error("the server is full")]
    ServerFull,
    #[error("a player with the same identity is already connected")]
    DuplicateLogin,
    #[error("the server is shutting down")]
    ShuttingDown,
    /// An extension (plugin) refused the login; the text is shown to the client.
    #[error("{0}")]
    Refused(String),
}

/// The two channel ends a frontend holds for one player.
///
/// The first update is always [`ViewUpdate::Join`]. Dropping `actions`, or
/// sending [`ClientAction::Disconnected`], removes the player from the core.
/// When the core drops its end of `updates`, the frontend must close the connection.
///
/// Both channels are bounded. The frontend must send actions with `try_send` and disconnect
/// its client when the queue is full (never `await` space from the network task on behalf of
/// a misbehaving client). A final [`ClientAction::Disconnected`] may be lost when the queue is
/// full; dropping `actions` conveys the same thing.
#[derive(Debug)]
pub struct PlayerConnection {
    pub actions: mpsc::Sender<ClientAction>,
    pub updates: mpsc::Receiver<ViewUpdate>,
}

/// Shared, opaque proof issued by a verifying frontend. The core just carries
/// this back alongside the exact, unedited chat text, never decodes the wire format.
/// Frontends must check the concrete proof type, sender, text and trust domain.
#[derive(Clone)]
pub struct ChatProof(pub Arc<dyn std::any::Any + Send + Sync>);

impl std::fmt::Debug for ChatProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChatProof")
    }
}

impl PartialEq for ChatProof {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Something the client did, already decoded and validated for format by the frontend.
///
/// The core validates every action against the true game state. A rejected action is answered
/// with the true state of whatever the client may have predicted (`BlockChange`, `SetSlot`,
/// `HeldSlot`, `Teleport`), never with an error.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientAction {
    /// The client finished loading and may be simulated (movement accepted from now on).
    Loaded,
    /// Java client tick boundary for the last known movement.
    ClientTickEnd,
    /// A request to enable or disable permitted creative flight.
    SetFlying(bool),
    Move {
        position: Option<Position>,
        rotation: Option<Rotation>,
        on_ground: bool,
    },
    /// A Bedrock position prediction. The frame id belongs to this input,
    /// not the world tick or the last packet seen by the frontend.
    PredictedMove {
        tick: u64,
        position: Position,
        rotation: Option<Rotation>,
        on_ground: bool,
    },
    /// The player started or stopped sneaking.
    SetSneaking(bool),
    /// The player started or stopped sprinting.
    SetSprinting(bool),
    /// The answer to a form the server sent (`None`: the player closed it).
    FormResponse {
        id: u32,
        response: Option<String>,
    },
    /// The player plays an emote (Bedrock).
    Emote {
        emote: String,
        ticks: u32,
    },
    /// A custom payload (plugin message) of a Java client. `minecraft:brand` and the channel
    /// registration payloads are handled by the core, everything else is passed to plugins.
    PluginMessage {
        channel: String,
        data: Vec<u8>,
    },
    /// The client's answer to a cookie request (None: it holds no such cookie).
    CookieResponse {
        key: String,
        data: Option<Vec<u8>>,
    },
    /// The client asks to start (or, from Bedrock, stop) gliding with an elytra.
    SetGliding(bool),
    Chat(String),
    VerifiedChat(String, ChatProof),
    /// A command line without the leading slash.
    Command(String),
    /// A partial command for completion, potentially including the slash.
    CommandSuggestions {
        id: i32,
        input: String,
    },
    /// The client changed its requested view distance, in chunks.
    ViewDistance(u8),
    /// The client changed which skin layers are visible.
    SetSkinParts(u8),
    /// Distinguish player content from system feedback even in plain-chat mode.
    ReceivePlayerChat(bool),
    /// The language the client announced while it was still configuring (before the join). It
    /// becomes the player's current locale without a `PlayerLocaleChangeEvent`.
    InitialLocale(String),
    /// The main hand the client announced while it was still configuring (`left`: the left hand); not a change.
    InitialMainHand {
        left: bool,
    },
    /// The client information of the play state carries this main hand; a different one is a change
    /// (`PlayerChangedMainHandEvent`).
    MainHand {
        left: bool,
    },
    /// Java: a `player_input` packet with its key bits (1 forward, 2 backward, 4 left, 8 right, 16 jump, 32 sneak,
    /// 64 sprint) (`PlayerInputEvent`).
    PlayerInput(u8),
    /// Java: a `custom_click_action` packet (a dialog button or a `custom` click event) with its optional NBT
    /// payload (`PlayerCustomClickEvent`).
    CustomClick {
        id: String,
        payload: Option<composter_nbt::Tag>,
    },
    /// Java: the recipe book asked to place the recipe `recipe` (a recipe name such as `minecraft:oak_planks`)
    /// (`PlayerRecipeBookClickEvent`).
    RecipeBookClick {
        recipe: String,
        shift: bool,
    },
    /// Bedrock's additional furnace settings, numbered in recipe book order.
    FurnaceOptions {
        book: u8,
        left_tab: u8,
        filtering: bool,
        layout: u8,
    },
    /// Java: the recipe book settings of one book changed (`book`: 0 crafting, 1 furnace, 2 blast furnace, 3 smoker)
    /// (`PlayerRecipeBookSettingsChangeEvent`).
    RecipeBookSettings {
        book: u8,
        open: bool,
        filtering: bool,
    },
    /// The client sent its language (client information) in the play state. A locale that differs
    /// from the current one is a change (`PlayerLocaleChangeEvent`).
    Locale(String),
    /// The client's answer to a resource pack the server pushed (`PlayerResourcePackStatusEvent`).
    ResourcePackStatus {
        pack: Uuid,
        status: ResourcePackStatus,
    },
    /// Resolved by the Bedrock frontend, never accepted from a client packet.
    SignedSkin(ProfileProperty),
    /// A replacement appearance from this session. The authenticated player is always the subject.
    BedrockSkin {
        native: Arc<[u8]>,
        pixels: Option<Arc<Skin>>,
    },
    /// The client swung an arm (without a target). Observers receive
    /// [`ViewUpdate::EntitySwing`]; the swinger itself does not.
    SwingArm,
    /// The player started breaking the block at `pos`. In creative mode, and for blocks that
    /// break instantly, the block breaks now.
    DigStart {
        pos: BlockPos,
        face: Face,
    },
    /// Change the contact face of an existing dig without restarting its timer.
    DigDirection {
        pos: BlockPos,
        face: Face,
    },
    /// The player stopped breaking before finishing.
    DigCancel {
        pos: BlockPos,
    },
    /// The player finished breaking the block. The core checks that enough time has passed
    /// since the matching `DigStart` for the block and the held tool.
    DigFinish {
        pos: BlockPos,
        face: Face,
    },
    /// A hand was used on a block face: interacts with the block (opens a chest, toggles a
    /// door) or places the held block item. `cursor` is the clicked point inside the block,
    /// each component in `0.0..=1.0`.
    UseItemOn {
        hand: Hand,
        pos: BlockPos,
        face: Face,
        cursor: [f32; 3],
    },
    /// A hand was used without a block target (starts eating, for example).
    UseItem {
        hand: Hand,
    },
    /// Air-use packet that also carries an instantaneous look direction (Java Edition).
    UseItemWithRotation {
        hand: Hand,
        rotation: Rotation,
    },
    /// The player stopped using the item early (released the button).
    ReleaseItem,
    /// Bedrock names the active hand/slot and distinguishes a charge
    /// completion notification from an ordinary release.
    ReleaseHeldItem { hand: Hand, slot: u8, completed_charge: bool },
    /// A melee attack on the entity with this network id.
    Attack {
        target: i32,
    },
    /// The player used a hand on a living world entity.
    InteractMob {
        target: i32,
        hand: Hand,
    },
    /// [`ClientAction::InteractMob`] with the point of the entity the player aimed at, relative to
    /// the entity's position (Java `interact`, Bedrock `UseItemOnEntity`). An armor stand uses it
    /// to tell which piece of equipment was clicked.
    InteractMobAt {
        target: i32,
        hand: Hand,
        location: [f64; 3],
    },
    /// The rider reports the position of the vehicle it controls (Java `move_vehicle`; Bedrock's
    /// predicted vehicle). The core validates it like vanilla `handleMoveVehicle`.
    VehicleMove {
        position: Position,
        rotation: Rotation,
        on_ground: bool,
    },
    /// The movement keys of a riding player (Java `player_input`, Bedrock `PlayerAuthInput`).
    RiderInput(RiderInput),
    /// `paddle_boat`: which paddles the rider moves.
    PaddleBoat {
        left: bool,
        right: bool,
    },
    /// The rider of a mount starts (`strength` `1..=100`) or stops (`0`) a jump.
    RidingJump {
        strength: u8,
    },
    /// The rider pressed the inventory key: a chest boat opens its chest, a horse its screen
    /// (`ServerboundPlayerCommandPacket.OPEN_INVENTORY`).
    OpenRiddenInventory,
    /// An operator used the client game mode switcher.
    RequestGameMode(GameMode),
    /// Resolve Bedrock's personal "default" at execution time, not at login.
    RequestOwnDefaultGameMode,
    /// Middle-click a block in the world.
    PickBlock(BlockPos),
    /// Pick a visible living entity's spawn egg.
    PickEntity(i32),
    /// The options screen changed the difficulty (ServerboundChangeDifficultyPacket).
    RequestDifficulty(composter_world::Difficulty),
    /// The options screen toggled the difficulty lock (ServerboundLockDifficultyPacket).
    LockDifficulty(bool),
    /// F3+I over a block (ServerboundBlockEntityTagQueryPacket): answered with [ViewUpdate::TagQuery].
    QueryBlockTag {
        transaction_id: i32,
        pos: BlockPos,
    },
    /// F3+I over an entity (ServerboundEntityTagQueryPacket): answered with [ViewUpdate::TagQuery].
    QueryEntityTag {
        transaction_id: i32,
        entity_id: i32,
    },
    /// The edit screen of a command block minecart (ServerboundSetCommandMinecartPacket).
    SetCommandMinecart {
        entity_id: i32,
        command: String,
        track_output: bool,
    },
    /// A spectator picked an entity to look through (ServerboundSpectatorActionPacket).
    SpectatorAction(i32),
    /// A spectator picked a player in the spectator teleport menu.
    SpectatePlayer(Uuid),
    /// The player selected a hotbar slot (`0..HOTBAR_SLOTS`).
    SetHeldSlot(u8),
    /// Creative mode only: put `item` (`None` clears) into `slot`, out of thin air. Allowed
    /// slots: [`Slot::Inventory`] and [`Slot::Cursor`].
    CreativeSetSlot {
        slot: Slot,
        item: Option<ItemStack>,
    },
    /// Creative mode only: throw this stack into the world, out of thin air.
    CreativeDrop(ItemStack),
    /// Move `count` items from one slot to another. The destination must be empty or hold a
    /// stack that [`ItemStack::stacks_with`] the source and has room for all `count` items.
    /// Armor slots accept only items equippable there.
    MoveItems {
        from: Slot,
        to: Slot,
        count: u8,
    },
    /// A single transfer between a carried bundle and another carried stack.
    BundleMove(Box<crate::bundle_move::BundleMove>),
    /// Ordered edits of carried bundles in a single item stack request.
    /// No step is visible until the whole transaction has passed its events.
    BundleMoves(Vec<crate::bundle_move::BundleMove>),
    /// A finished quick-craft (drag) over two or more slots (`AbstractContainerMenu.doClick`,
    /// `QUICK_CRAFT` end stage). `mode` is the drag type: 0 splits the cursor evenly, 1 puts one
    /// item into each slot, 2 (creative only) fills each slot with a full stack. `placements`
    /// holds the dragged slots with the stack each one holds afterwards (CraftBukkit's
    /// `draggedSlots`); `cursor` is what stays on the cursor. Fires the extension's drag event
    /// instead of one `InventoryAction` per slot.
    DragItems {
        mode: u8,
        placements: Vec<(Slot, ItemStack)>,
        cursor: Option<ItemStack>,
    },
    /// Exchange the contents of two slots (either may be empty).
    SwapItems {
        a: Slot,
        b: Slot,
    },
    /// Throw `count` items from a slot into the world.
    DropItems {
        from: Slot,
        count: u8,
    },
    /// Craft the current recipe up to `times` times (as often as ingredients and room allow, at
    /// least once or the action is rejected) and put the results into `to`: a specific slot
    /// (cursor or inventory, must stack), or with `None` anywhere in the main inventory.
    Craft {
        times: u8,
        to: Option<Slot>,
    },
    /// A recipe selection with explicit ingredient slots and destinations for its results.
    CraftRecipe {
        request_id: i32,
        request: crate::crafting::CraftRequest,
    },
    RecipeBookSeen(String),
    /// Java: the advancement screen opened the tab of this root advancement (`seen_advancements`).
    AdvancementTab(String),
    /// The client asked for the game rule values (`ServerboundClientCommandPacket`
    /// `REQUEST_GAMERULE_VALUES`); only operators are answered.
    RequestGameRuleValues,
    /// Java: the operator's game rule screen changed rules (`ServerboundSetGameRulePacket`):
    /// the rule key and the value text; only operators are obeyed.
    SetGameRules(Vec<(String, String)>),
    /// Java: the client opened the statistics screen (`ServerboundClientCommandPacket`
    /// `REQUEST_STATS`); answered with the changed stats.
    RequestStats,
    /// The player pressed button `n` of the open window (the offer of an enchanting table).
    MenuButton(u8),
    /// Bedrock stonecutter preview. Bound to an actual open station and its
    /// input, independently of a later item stack request taking the result.
    StonecutterPreview {
        station: crate::extension::ContainerId,
        input: u32,
        index: Option<usize>,
    },
    /// The text of an anvil's rename field changed.
    RenameItem(String),
    /// The player picked offer `n` in the open merchant window (`Select Trade`).
    SelectTrade(usize),
    /// The player toggled slot `slot` (`0..9`) of the open crafter window
    /// (`ServerboundContainerSlotStateChangedPacket`).
    CrafterSlotState {
        slot: u8,
        enabled: bool,
    },
    /// The player confirmed the effects of the open beacon window (`ServerboundSetBeaconPacket`,
    /// Bedrock `BeaconPayment`): the mob effect registry ids, `None` for no effect.
    SetBeacon {
        primary: Option<i32>,
        secondary: Option<i32>,
    },
    /// The player edited a book in `slot` of the inventory (`ServerboundEditBookPacket`,
    /// Bedrock `BookEdit`): the pages and, when signing, the title.
    EditBook {
        slot: u8,
        pages: Vec<String>,
        title: Option<String>,
    },
    /// A Bedrock lectern screen turned to `page` or took the book (`LecternUpdate`).
    LecternUpdate {
        pos: BlockPos,
        page: i32,
        take: bool,
    },
    /// The player finished editing a sign (`ServerboundSignUpdatePacket`, Bedrock
    /// `BlockActorData`): the four lines of one side.
    UpdateSign {
        pos: BlockPos,
        front: bool,
        lines: [String; 4],
    },
    /// The player confirmed the command block edit screen (`ServerboundSetCommandBlockPacket`,
    /// Bedrock `CommandBlockUpdate`). `mode` is the `CommandBlockEntity.Mode` ordinal: 0 chain,
    /// 1 repeating, 2 impulse.
    SetCommandBlock {
        pos: BlockPos,
        command: String,
        mode: u8,
        track_output: bool,
        conditional: bool,
        automatic: bool,
    },
    /// A structure block screen was used (`set_structure_block`).
    SetStructureBlock(Box<StructureBlockEdit>),
    ReadStructure { pos: BlockPos, name: String, operation: StructureRead },
    /// A jigsaw block was edited (`set_jigsaw_block`).
    SetJigsawBlock(Box<JigsawBlockEdit>),
    /// "Generate" was pressed on a jigsaw block (`jigsaw_generate`).
    JigsawGenerate {
        pos: BlockPos,
        levels: i32,
        keep_jigsaws: bool,
    },
    /// The client closed its window: the open container, or its own inventory screen. The core
    /// returns cursor and crafting-grid items to the inventory (or drops them).
    CloseContainer,
    /// The client asked for the full data of a map (Bedrock `MapInfoRequest`).
    MapInfoRequest(i32),
    /// Refresh the exact locked copy already produced by a cartography transaction.
    RefreshLockedMap { original: i32, copy: i32 },
    /// The dead player asked to respawn.
    Respawn,
    /// The player asked to leave the bed they sleep in (Java "stop sleeping" player command,
    /// Bedrock `PlayerAction` stop sleeping).
    StopSleeping,
    /// Barrier: the core answers with [`ViewUpdate::Synced`] with the same token once it has
    /// applied every action sent before this one and queued the updates they caused. A frontend
    /// uses it to acknowledge predicted block changes and to answer inventory transactions only
    /// after the corrections were sent. The answer comes at the end of the tick in which the
    /// barrier was handled, after every update the tick's actions caused (including the
    /// coalesced [`ViewUpdate::LightUpdate`]).
    Sync(u64),
    /// The connection is gone. No further actions follow.
    Disconnected,
}

/// A change of the world border as the Java protocol carries it (all times in ticks).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BorderUpdate {
    /// The whole border (`ClientboundInitializeBorderPacket`).
    Initialize {
        center_x: f64,
        center_z: f64,
        old_size: f64,
        new_size: f64,
        lerp_ticks: i64,
        absolute_max_size: i32,
        warning_blocks: i32,
        warning_ticks: i32,
    },
    Center {
        x: f64,
        z: f64,
    },
    /// The border jumped to this size.
    Size(f64),
    /// The border moves from `old_size` to `new_size` over `ticks`.
    Lerp {
        old_size: f64,
        new_size: f64,
        ticks: i64,
    },
    WarningTime(i32),
    WarningBlocks(i32),
}

/// A player's move into another dimension; see [`ViewUpdate::ChangeDimension`].
#[derive(Debug, Clone, PartialEq)]
pub struct DimensionChange {
    pub dimension: Dimension,
    /// Where the player stands in the new dimension.
    pub position: Position,
    pub rotation: Rotation,
    /// The shared compass target, independent of the dimension being entered.
    pub spawn_dimension: Dimension,
    pub spawn: (i32, i32, i32),
    pub spawn_rotation: Rotation,
    pub sea_level: i32,
    pub is_flat: bool,
    pub seed: i64,
    /// A move by portal or command: the player's attributes and entity data stay. False after
    /// a death (the player is a fresh body).
    pub keep_data: bool,
}

/// Everything a frontend needs to put the client into the world.
///
/// Right after [`ViewUpdate::Join`] and before the first chunk the core sends the rest of the
/// initial state as ordinary updates: `Commands`, `Time`, `Health`, `HeldSlot`, and one
/// `SetSlot` per non-empty inventory slot.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinInfo {
    /// Persisted world age in ticks, not the time of day.
    pub world_age: u64,
    /// World default may differ from a returning player's saved mode.
    pub default_game_mode: GameMode,
    /// Smoothed weather in this dimension. No precipitation in the Nether or End.
    pub rain_level: f32,
    pub thunder_level: f32,
    pub difficulty: composter_world::Difficulty,
    /// The server is hardcore (the join packet's flag, Bedrock's `hardcore`).
    pub hardcore: bool,
    /// May differ from the player's saved level or personal respawn point.
    pub spawn_dimension: Dimension,
    pub spawn_rotation: Rotation,
    /// Network entity ID of this player.
    pub entity_id: i32,
    pub game_mode: GameMode,
    pub flying: bool,
    /// Dimension key, for example `minecraft:overworld`.
    pub dimension: String,
    /// Level keys of every dimension this server has a world for (the three vanilla ones, then
    /// the created worlds that are loaded): the server's own list, not process-wide state.
    pub levels: Vec<String>,
    pub position: Position,
    pub rotation: Rotation,
    /// Effective view distance in chunks (after clamping).
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub max_players: u32,
    /// World spawn point (block coordinates).
    pub spawn: (i32, i32, i32),
    /// Sea level of the dimension, as a block Y coordinate.
    pub sea_level: i32,
    /// Whether the world is a superflat world (a client rendering hint).
    pub is_flat: bool,
    /// The world seed (a client rendering hint; frontends may hash or hide it).
    pub seed: i64,
    /// Whether the player is a server operator.
    pub op: bool,
    /// The world's game rules; frontends mirror the ones their client displays
    /// (`reduced_debug_info`, `immediate_respawn`, `limited_crafting`, Bedrock's list).
    pub rules: composter_world::gamerules::GameRules,
}

/// One row of the player list (tab list).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerListEntry {
    pub entity_id: i32,
    pub profile: PlayerProfile,
    pub game_mode: GameMode,
    /// Name shown in the list instead of the profile name.
    pub display_name: Option<String>,
}

/// An entity that entered a player's view, with its state at that moment.
#[derive(Debug, Clone, PartialEq)]
pub struct EntitySpawn {
    pub entity_id: i32,
    pub uuid: Uuid,
    pub kind: EntityKind,
    pub position: Position,
    pub rotation: Rotation,
    pub velocity: Velocity,
    /// `Entity.DATA_CUSTOM_NAME` of every entity that is not a mob or an armor stand (those carry theirs in
    /// their own state).
    pub custom_name: Option<composter_nbt::Tag>,
    /// `Entity.DATA_CUSTOM_NAME_VISIBLE` of the same entities.
    pub name_visible: bool,
}

/// AreaEffectCloud's waiting state and 26.3 particle type / stream-codec options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudVisual {
    pub waiting: bool,
    pub particle_id: i32,
    pub particle_options: Vec<u8>,
}

/// What an entity is.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum EntityKind {
    /// A player; the profile (name, skin) was already announced via [`ViewUpdate::PlayerListAdd`].
    /// The spawn is followed by `EntityEquipment` for each non-empty equipment slot and by
    /// `EntityFlags` if any flag is set.
    Player,
    /// A dropped item lying in the world.
    Item {
        stack: ItemStack,
    },
    /// A thrown item, with its owner and the one-item stack used for rendering.
    Projectile {
        kind: ProjectileKind,
        owner: i32,
        stack: ItemStack,
    },
    Mob(MobState),
    /// A lightning bolt; it removes itself on the client and is despawned by the core.
    Lightning,
    /// An experience orb carrying `value` points (one of the vanilla orb sizes, which also
    /// selects the icon). Merged orbs keep their value; only their pickup count grows.
    ExperienceOrb {
        value: i32,
    },
    /// A lingering potion's cloud (`minecraft:area_effect_cloud`); `color` is RGB.
    AreaEffectCloud {
        radius: f32,
        color: i32,
        visual: CloudVisual,
    },
    /// A primed TNT block entity; `fuse` is the remaining fuse in ticks (the client counts it
    /// down by itself).
    PrimedTnt {
        fuse: i32,
    },
    /// An end crystal (`minecraft:end_crystal`; `ender_crystal` on Bedrock). `beam_target` is the
    /// block its beam points at; `show_bottom` draws the bedrock base.
    EndCrystal {
        beam_target: Option<composter_world::BlockPos>,
        show_bottom: bool,
    },
    /// A falling block (`minecraft:falling_block`) carrying `state`.
    FallingBlock {
        state: composter_world::BlockState,
    },
    /// A boat, chest boat, raft or minecart.
    Vehicle(VehicleSpawn),
    /// An item frame, glow item frame, painting or cushion.
    Hanging(HangingSpawn),
    /// A display, interaction, evoker fangs, leash knot or ominous item spawner.
    Special(SpecialSpawn),
}

/// The entity types with no behaviour of their own that the clients show from synched data only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialKind {
    BlockDisplay,
    ItemDisplay,
    TextDisplay,
    Interaction,
    /// Never sent to a client (vanilla: `Markers should never be sent`).
    Marker,
    EvokerFangs,
    LeashKnot,
    OminousItemSpawner,
}

impl SpecialKind {
    pub const ALL: [SpecialKind; 8] = [
        SpecialKind::BlockDisplay,
        SpecialKind::ItemDisplay,
        SpecialKind::TextDisplay,
        SpecialKind::Interaction,
        SpecialKind::Marker,
        SpecialKind::EvokerFangs,
        SpecialKind::LeashKnot,
        SpecialKind::OminousItemSpawner,
    ];

    /// The registry id.
    pub fn name(self) -> &'static str {
        match self {
            SpecialKind::BlockDisplay => "minecraft:block_display",
            SpecialKind::ItemDisplay => "minecraft:item_display",
            SpecialKind::TextDisplay => "minecraft:text_display",
            SpecialKind::Interaction => "minecraft:interaction",
            SpecialKind::Marker => "minecraft:marker",
            SpecialKind::EvokerFangs => "minecraft:evoker_fangs",
            SpecialKind::LeashKnot => "minecraft:leash_knot",
            SpecialKind::OminousItemSpawner => "minecraft:ominous_item_spawner",
        }
    }

    pub fn from_name(name: &str) -> Option<SpecialKind> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// `Display` family.
    pub fn is_display(self) -> bool {
        matches!(
            self,
            SpecialKind::BlockDisplay | SpecialKind::ItemDisplay | SpecialKind::TextDisplay
        )
    }
}

/// One synched value of a [`SpecialSpawn`]; the serializer follows from the variant.
#[derive(Debug, Clone, PartialEq)]
pub enum SpecialValue {
    Byte(u8),
    Int(i32),
    Float(f32),
    Bool(bool),
    /// `EntityDataSerializers.VECTOR3`.
    Vector3([f32; 3]),
    /// `EntityDataSerializers.QUATERNION` (x, y, z, w).
    Quaternion([f32; 4]),
    /// `EntityDataSerializers.BLOCK_STATE`: the state id.
    BlockState(u32),
    /// `EntityDataSerializers.ITEM_STACK`.
    Item(Option<ItemStack>),
    /// `EntityDataSerializers.COMPONENT` as NBT.
    Component(composter_nbt::Tag),
}

/// What the clients are told about a [`SpecialKind`] entity: its Java synched data by index.
#[derive(Debug, Clone, PartialEq)]
pub struct SpecialSpawn {
    pub kind: SpecialKind,
    pub data: Vec<(u8, SpecialValue)>,
}

/// What the clients display of an armor stand (`ArmorStand` synched data and equipment). The
/// frontends send the equipment as `EntityEquipment`-like packets after the spawn.
#[derive(Debug, Clone, PartialEq)]
pub struct ArmorStandSpawn {
    pub small: bool,
    pub show_arms: bool,
    pub no_base_plate: bool,
    pub marker: bool,
    pub invisible: bool,
    /// The stand is burning.
    pub on_fire: bool,
    /// Head, body, left arm, right arm, left leg and right leg rotations in degrees.
    pub pose: [[f32; 3]; 6],
    /// Main hand, off hand, feet, legs, chest and head.
    pub equipment: [Option<ItemStack>; 6],
    /// `Entity.DATA_CUSTOM_NAME` as NBT.
    pub custom_name: Option<composter_nbt::Tag>,
    /// `Entity.DATA_CUSTOM_NAME_VISIBLE`.
    pub name_visible: bool,
}

/// A hanging entity as the frontends draw it. Its position is the block cell it occupies (cushions
/// and armor stands, which share this representation, stand at the spawn position).
#[derive(Debug, Clone, PartialEq)]
pub struct HangingSpawn {
    /// The block cell (`BlockAttachedEntity.getPos`).
    pub block_pos: composter_world::BlockPos,
    /// The way the entity faces: away from the block it hangs on. Always horizontal for a
    /// painting.
    pub facing: composter_world::Face,
    pub kind: HangingAppearance,
}

/// What a [`HangingSpawn`] shows.
#[derive(Debug, Clone, PartialEq)]
pub enum HangingAppearance {
    ItemFrame {
        glow: bool,
        /// The framed stack (count 1).
        item: Option<ItemStack>,
        /// Eighths of a turn, `0..8`.
        rotation: u8,
        invisible: bool,
    },
    Painting {
        /// Index into `composter_data::paintings::VARIANTS` (the registry id).
        variant: u8,
    },
    /// A cushion (`minecraft:cushion`); the spawn position and rotation place it.
    Cushion {
        /// `DyeColor` id, `0` white to `15` black.
        color: u8,
    },
    /// An armor stand (`minecraft:armor_stand`); the spawn position and rotation place it.
    ArmorStand(Box<ArmorStandSpawn>),
}

/// One decoration of a map (`MapDecoration`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapIcon {
    pub kind: MapIconKind,
    pub x: i8,
    pub y: i8,
    /// `0..16`.
    pub rotation: u8,
    pub name: Option<String>,
}

/// The decoration types the server places (`MapDecorationTypes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapIconKind {
    Player,
    Frame,
    PlayerOffMap,
    PlayerOffLimits,
    /// Any other `MapDecorationTypes` entry (structure markers, banners), by its registry id
    /// (see `game::maps::DECORATION_TYPES`).
    Registry(u8),
}

/// A rectangle of map colours (`MapItemSavedData.MapPatch`); `colors` is row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapPatch {
    pub start_x: u8,
    pub start_y: u8,
    pub width: u8,
    pub height: u8,
    pub colors: Vec<u8>,
}

/// What a client is told about one map (`ClientboundMapItemDataPacket`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapUpdate {
    pub map_id: i32,
    /// `0..=4`.
    pub scale: u8,
    pub locked: bool,
    pub dimension: Dimension,
    pub center: (i32, i32),
    /// `None`: the decorations are not part of this update.
    pub icons: Option<Vec<MapIcon>>,
    pub patch: Option<MapPatch>,
}

/// A vehicle as the frontends draw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VehicleSpawn {
    /// Registry id of the entity type (`minecraft:oak_boat`, `minecraft:chest_minecart`, ...).
    pub name: &'static str,
    /// Active strokes for a Java viewer first tracking a moving boat.
    pub paddles: (bool, bool),
    /// Bedrock boat variant (wood) when the vehicle is a boat.
    pub boat_variant: u8,
}

/// The movement keys a rider holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RiderInput {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
}

/// `BossEvent.BossBarColor` in protocol order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BossBarColor {
    Pink,
    Blue,
    Red,
    Green,
    Yellow,
    Purple,
    White,
}

/// `BossEvent.BossBarOverlay` in protocol order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BossBarOverlay {
    Progress,
    Notched6,
    Notched10,
    Notched12,
    Notched20,
}

/// One operation of a boss bar.
#[derive(Debug, Clone, PartialEq)]
pub enum BossBarUpdate {
    Add {
        name: String,
        progress: f32,
        color: BossBarColor,
        overlay: BossBarOverlay,
        darken_screen: bool,
        play_music: bool,
        create_fog: bool,
    },
    Remove,
    Progress(f32),
    Name(String),
}

/// The creeper-only part of a mob's appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreeperState {
    /// `Creeper.DATA_SWELL_DIR`: `1` swelling, `-1` deflating.
    pub swell_dir: i8,
    pub powered: bool,
    pub ignited: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MobState {
    pub kind: u32,
    pub health: f32,
    pub max_health: f32,
    pub baby: bool,
    pub chicken_variant: Option<ChickenVariant>,
    /// Slime size (1, 2, 4); 0 for every other species.
    pub size: u8,
    /// A spider pressed against a wall.
    pub climbing: bool,
    /// `Entity.DATA_TICKS_FROZEN` (powder snow freezing).
    pub ticks_frozen: i32,
    /// The mob is on fire.
    pub burning: bool,
    /// The invisibility effect.
    pub invisible: bool,
    /// The glowing effect.
    pub glowing: bool,
    /// Set for creepers.
    pub creeper: Option<CreeperState>,
    /// The ender dragon's phase id (`EnderDragonPhase.getId`); `None` for every other species.
    pub dragon_phase: Option<u8>,
    /// Set for villagers and wandering traders.
    pub npc: Option<NpcState>,
    /// What the mob does with its hands (bow draw, raised arms).
    pub pose: MobPose,
    /// `Entity.DATA_CUSTOM_NAME`: the `CustomName` component as NBT (a string or a compound).
    pub custom_name: Option<composter_nbt::Tag>,
    /// `Entity.DATA_CUSTOM_NAME_VISIBLE`.
    pub name_visible: bool,
}

/// The plain text of a custom name component for frontends that only show strings (Bedrock's
/// name tag): `text`, a translatable key resolved for the names the server itself sets, and the
/// `extra` siblings. Legacy `§` codes in a plain string stay (both clients render them).
pub fn custom_name_text(name: &composter_nbt::Tag) -> String {
    use composter_nbt::Tag;
    match name {
        Tag::String(s) => s.clone(),
        Tag::Compound(c) => {
            let mut out = if let Some(text) = c.get_str("text") {
                text.to_owned()
            } else if let Some(key) = c.get_str("translate") {
                match key {
                    "entity.minecraft.killer_bunny" => "The Killer Bunny".to_owned(),
                    other => other.to_owned(),
                }
            } else {
                String::new()
            };
            if let Some(Tag::List(items)) = c.get("extra") {
                for item in items {
                    out.push_str(&custom_name_text(item));
                }
            }
            out
        }
        Tag::List(items) => items.iter().map(custom_name_text).collect(),
        _ => String::new(),
    }
}

/// The arm state of an attacking mob: the Java living-entity "using item" flag and the mob
/// "aggressive" flag, and the pillager's crossbow charging flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MobPose {
    /// `LivingEntity.isUsingItem` (a bow being drawn, a crossbow being charged).
    pub using_item: bool,
    /// `Mob.isAggressive` (arms raised, bow aimed).
    pub aggressive: bool,
    /// `Pillager.isChargingCrossbow`.
    pub charging_crossbow: bool,
    /// The species look both editions show: fox type, llama, axolotl and parrot variant
    /// (the same numbering in Java and Bedrock).
    pub variant: Option<i32>,
    /// Cat/wolf appearance. Registry keys, not network ordinals: the editions
    /// use different orders even where they agree on the name.
    pub pet: Option<PetAppearance>,
    /// The block state an enderman carries (Java only).
    pub carried: Option<u32>,
    /// A warden's pose in the Java `Pose` numbering (0 standing, 11 roaring, 12 sniffing,
    /// 13 emerging, 14 digging).
    pub warden_pose: u8,
    /// A warden is charging its sonic boom.
    pub sonic_boom: bool,
    /// A warden's `CLIENT_ANGER_LEVEL` (the active anger, which drives the heartbeat).
    pub anger_level: i32,
    /// A goat's `(screaming, has left horn, has right horn)`.
    pub goat: Option<(bool, bool, bool)>,
    /// A goat is charging at its target (Ram::Charge; Bedrock RAM_ATTACK flag).
    pub ramming: bool,
    /// An allay dances (Bedrock DANCING flag).
    pub dancing: bool,
    /// What the other species with their own entity data show (see [`SpeciesPose`]).
    pub species: SpeciesPose,
    /// More per species entity data, by class and field name (Java only).
    pub extra: [Option<ExtraData>; 6],
    /// Bedrock actor flags (`entity_flag` indices) that are set for the mob.
    pub actor_flags: u128,
    /// A tropical fish's look for Bedrock: `[shape (0 small, 1 large), pattern index, base
    /// colour, pattern colour]` (the colours are dye ids, as in Java).
    pub tropical_fish: Option<[u8; 4]>,
}

/// One synced field of a species' own entity data class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtraData {
    pub class: &'static str,
    pub field: &'static str,
    pub value: ExtraValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtraValue {
    Bool(bool),
    /// A `BYTE` field.
    Byte(u8),
    Int(i32),
    Long(i64),
    /// A `Pose` id.
    Pose(u8),
    /// A registry backed serializer that carries one varint (a frog variant).
    Registry(i32),
    /// `OPTIONAL_UNSIGNED_INT`.
    Optional(Option<i32>),
}

impl MobPose {
    /// Adds a synced field in the first free slot.
    pub fn with_extra(
        mut self,
        class: &'static str,
        field: &'static str,
        value: ExtraValue,
    ) -> Self {
        if let Some(slot) = self.extra.iter_mut().find(|s| s.is_none()) {
            *slot = Some(ExtraData {
                class,
                field,
                value,
            });
        }
        self
    }

    /// Sets a Bedrock actor flag.
    pub fn with_flag(mut self, flag: u32, on: bool) -> Self {
        if on {
            self.actor_flags |= 1u128 << flag;
        }
        self
    }
}

/// Per species entity data of the mobs of `docs/parity/game/MOBS-5.md`, in the numbering both
/// editions use (a direction is the 3D data value: 0 down, 1 up, 2 north, 3 south, 4 west,
/// 5 east).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpeciesPose {
    #[default]
    None,
    /// `Shulker`: the face it is attached to, the raw peek amount (0 to 100) and its colour
    /// (`DyeColor` id, 16 for none).
    Shulker { face: u8, peek: u8, color: u8 },
    /// A mob whose only extra entity data is its Java `Pose` id (a breeze).
    Pose(u8),
    /// The flag byte of a fox (`Fox.DATA_FLAGS_ID`: sitting 1, crouching 4, interested 8,
    /// pouncing 16, sleeping 32, faceplanted 64, defending 128) or a bee (`Bee.DATA_FLAGS_ID`:
    /// has nectar 8, has stung 4, roll 2).
    Flags(u8),
    /// The enum state of an armadillo (`ARMADILLO_STATE`: idle 0, rolling 1, scared 2,
    /// unrolling 3) or a sniffer (`DATA_STATE`: idling 0 to rising 6).
    State(u8),
    /// An axolotl that is playing dead.
    PlayingDead(bool),
    /// A sheep: the DyeColor id and whether it is sheared (Sheep.DATA_WOOL_ID).
    Wool { color: u8, sheared: bool },
    /// Whether a snow golem wears its pumpkin (SnowGolem.DATA_PUMPKIN_ID).
    Pumpkin(bool),
    /// Whether a bogged is sheared (Bogged.DATA_SHEARED).
    Sheared(bool),
}

/// What the clients show of a villager or wandering trader (`VillagerData`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NpcState {
    /// False for the wandering trader.
    pub villager: bool,
    /// `minecraft:villager_profession` protocol id.
    pub profession: u8,
    /// `minecraft:villager_type` protocol id.
    pub villager_type: u8,
    pub level: i32,
    /// The trade experience (`VillagerData` xp); frontends without the level bar of the Java
    /// merchant window (Bedrock) show it through entity data.
    pub xp: i32,
    /// The head shakes (the villager refused to trade).
    pub unhappy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChickenVariant {
    Temperate,
    Cold,
    Warm,
}

/// Trusted extensions may change one viewer's presentation, never the saved
/// mob. None restores the live value; Clear drops all overrides for this mob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobDisplayOverride {
    BeeNectar(Option<bool>),
    ChickenClimate(Option<ChickenVariant>),
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectileKind {
    Snowball,
    Egg,
    EnderPearl,
    /// A thrown bottle o' enchanting: breaks into 3 to 11 experience points.
    ExperienceBottle,
    /// An arrow (also tipped arrows: the potion lives in the stack's components).
    Arrow,
    SpectralArrow,
    Trident,
    /// A thrown splash potion (the potion lives in the stack's components).
    SplashPotion,
    /// A thrown lingering potion.
    LingeringPotion,
    /// A ghast's large fireball (explodes; a player's hit sends it back).
    Fireball,
    /// A blaze's small fireball (sets what it hits on fire).
    SmallFireball,
    /// The ender dragon's fireball: leaves a dragon breath cloud where it lands.
    DragonFireball,
    /// A firework rocket (the stack carries the `fireworks` component).
    Firework,
    /// A thrown eye of ender flying towards the nearest stronghold.
    EyeOfEnder,
    /// A wind charge thrown by a player or a dispenser (`minecraft:wind_charge`): bursts into a
    /// gust that pushes entities and triggers doors, buttons and the like.
    WindCharge,
    /// A breeze's wind charge (`minecraft:breeze_wind_charge`).
    BreezeWindCharge,
    /// A shulker's bullet (`minecraft:shulker_bullet`): homes in on its target and makes it
    /// levitate.
    ShulkerBullet,
    /// A llama's spit (`minecraft:llama_spit`).
    LlamaSpit,
    /// A fishing bobber (`minecraft:fishing_bobber`, Bedrock `minecraft:fishing_hook`).
    FishingBobber,
    /// A wither's black skull (`minecraft:wither_skull`).
    WitherSkull,
    /// A wither's blue skull (`WitherSkull.isDangerous`; Bedrock `minecraft:wither_skull_dangerous`).
    DangerousWitherSkull,
}

impl ProjectileKind {
    pub const fn entity_name(self) -> &'static str {
        match self {
            Self::SplashPotion => "minecraft:splash_potion",
            Self::LingeringPotion => "minecraft:lingering_potion",
            Self::Snowball => "minecraft:snowball",
            Self::Egg => "minecraft:egg",
            Self::EnderPearl => "minecraft:ender_pearl",
            Self::ExperienceBottle => "minecraft:experience_bottle",
            Self::Arrow => "minecraft:arrow",
            Self::SpectralArrow => "minecraft:spectral_arrow",
            Self::Trident => "minecraft:trident",
            Self::Fireball => "minecraft:fireball",
            Self::SmallFireball => "minecraft:small_fireball",
            Self::DragonFireball => "minecraft:dragon_fireball",
            Self::Firework => "minecraft:firework_rocket",
            Self::EyeOfEnder => "minecraft:eye_of_ender",
            Self::WindCharge => "minecraft:wind_charge",
            Self::BreezeWindCharge => "minecraft:breeze_wind_charge",
            Self::ShulkerBullet => "minecraft:shulker_bullet",
            Self::LlamaSpit => "minecraft:llama_spit",
            Self::FishingBobber => "minecraft:fishing_bobber",
            Self::WitherSkull | Self::DangerousWitherSkull => "minecraft:wither_skull",
        }
    }

    /// The Bedrock actor identifier (Bedrock has no spectral arrow actor).
    pub const fn bedrock_name(self) -> &'static str {
        match self {
            Self::SplashPotion => "minecraft:splash_potion",
            Self::LingeringPotion => "minecraft:lingering_potion",
            Self::Snowball => "minecraft:snowball",
            Self::Egg => "minecraft:egg",
            Self::EnderPearl => "minecraft:ender_pearl",
            Self::ExperienceBottle => "minecraft:xp_bottle",
            Self::Arrow | Self::SpectralArrow => "minecraft:arrow",
            Self::Trident => "minecraft:thrown_trident",
            Self::Fireball => "minecraft:fireball",
            Self::SmallFireball => "minecraft:small_fireball",
            Self::DragonFireball => "minecraft:dragon_fireball",
            Self::Firework => "minecraft:fireworks_rocket",
            Self::EyeOfEnder => "minecraft:eye_of_ender_signal",
            Self::WindCharge => "minecraft:wind_charge_projectile",
            Self::BreezeWindCharge => "minecraft:breeze_wind_charge_projectile",
            Self::ShulkerBullet => "minecraft:shulker_bullet",
            Self::LlamaSpit => "minecraft:llama_spit",
            Self::FishingBobber => "minecraft:fishing_hook",
            Self::WitherSkull => "minecraft:wither_skull",
            Self::DangerousWitherSkull => "minecraft:wither_skull_dangerous",
        }
    }

    /// `AbstractWindCharge`: a hurting projectile that never slows down or falls and bursts on
    /// contact.
    pub const fn is_wind_charge(self) -> bool {
        matches!(self, Self::WindCharge | Self::BreezeWindCharge)
    }

    pub const fn is_fireball(self) -> bool {
        matches!(
            self,
            Self::Fireball
                | Self::SmallFireball
                | Self::DragonFireball
                | Self::WitherSkull
                | Self::DangerousWitherSkull
        )
    }

    /// Arrows and tridents: shot weapons with stuck state, as opposed to thrown items that
    /// render from their item stack.
    pub const fn is_shot(self) -> bool {
        matches!(self, Self::Arrow | Self::SpectralArrow | Self::Trident)
    }
}

/// What the clients display about an arrow or trident beyond its position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProjectileStateData {
    /// Critical arrow (particle trail).
    pub crit: bool,
    /// Stuck in a block.
    pub in_ground: bool,
    pub pierce_level: u8,
    /// Burning (flame).
    pub on_fire: bool,
    /// Trident: loyalty level and enchantment glint.
    pub loyalty: u8,
    pub foil: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityStatus {
    /// The entity took damage (red flash, hurt sound).
    Hurt,
    /// The entity died (death animation). A despawn follows for non-players; a dead player
    /// stays until it respawns or leaves.
    Death,
    /// Feeding an eligible animal started its breeding state.
    InLove,
    /// A firework rocket burst (clients play the explosion of its item).
    FireworkExplode,
    /// A totem of undying saved the entity (entity event 35; Bedrock actor event 65).
    TotemUse,
    /// An armor stand was hit but not broken (entity event 32: hit sound and wobble).
    ArmorStandHit,
    /// A fishing bobber was reeled in with an entity on it (`FISHING_ROD_REEL_IN`).
    FishingRodReelIn,
    /// A warden or sculk sensor's tendrils shiver (`EntityEvent` 61).
    TendrilsShiver,
    /// A warden charges its sonic boom (`EntityEvent` 62).
    SonicCharge,
    /// A warden's melee swing (`EntityEvent` 4).
    MeleeAttack,
    /// A goat starts lowering its head to ram (`EntityEvent` 58).
    GoatRamStart,
    /// A goat stops preparing or ramming (`EntityEvent` 59).
    GoatRamStop,
    /// A Java entity event by id that only Java shows (an armadillo peeking, 64).
    Event(u8),
}

/// A command the client may offer for completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandInfo {
    /// Without the leading slash, lower case.
    pub name: String,
    pub description: String,
    /// An extension label can shadow a built-in command with a different grammar.
    pub is_extension: bool,
    /// An extension must explicitly advertise this label for each permitted player.
    pub requires_permission: bool,
}

/// The scoreboard sidebar as one player sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidebar {
    pub title: String,
    /// Top to bottom; at most 15 lines. The number is shown right-aligned next to the text.
    pub lines: Vec<(String, i32)>,
}

/// One attribute of an `Update Attributes` packet with its modifiers.
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeSnapshot {
    /// `minecraft:attribute` registry id.
    pub attribute: i32,
    pub base: f64,
    /// `(modifier id, amount, operation)`; operation 0 add value, 1 add multiplied base,
    /// 2 add multiplied total.
    pub modifiers: Vec<(String, f64, u8)>,
}

impl AttributeSnapshot {
    /// The effective value: the base plus the add values, times one plus the multiplied-base amounts, times
    /// each multiplied-total factor (`AttributeInstance.calculateValue`).
    pub fn value(&self) -> f64 {
        let (mut add, mut scalar, mut total) = (0.0, 1.0, 1.0);
        for (_, amount, op) in &self.modifiers {
            match *op {
                1 => scalar += amount,
                2 => total *= 1.0 + amount,
                _ => add += amount,
            }
        }
        (self.base + add) * scalar * total
    }

    /// The Bedrock `UpdateAttributes` name of the attributes the Bedrock client models on a player; the
    /// others have no Bedrock counterpart.
    pub fn bedrock_name(&self) -> Option<&'static str> {
        Some(match self.attribute {
            20 => "minecraft:knockback_resistance",
            21 => "minecraft:luck",
            26 => "minecraft:movement",
            _ => return None,
        })
    }
}

/// An advancement the client learns about, with the position the advancement screen draws it at.
#[derive(Debug, Clone, PartialEq)]
pub struct AdvancementNode {
    pub id: String,
    pub x: f32,
    pub y: f32,
}

/// What a locator bar waypoint packet does (`ClientboundTrackedWaypointPacket.Operation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaypointOp {
    Track,
    Untrack,
    Update,
}

/// How the client learns where a waypoint is (`TrackedWaypoint.Type`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WaypointPosition {
    /// An untrack carries no position.
    Empty,
    /// `Vec3iWaypoint`: the block position of a transmitter in view.
    Block([i32; 3]),
    /// `ChunkWaypoint`: only the chunk (transmitter outside the view distance).
    Chunk { x: i32, z: i32 },
    /// `AzimuthWaypoint`: only the direction in radians (transmitter really far away).
    Azimuth(f32),
}

/// Server-defined camera, with per-connection settings granted by `/aimassist`.
pub const ASSISTED_FIRST_PERSON: &str = "mcs:assisted_first_person";
/// Optional, server-owned accessibility preset. Not a vanilla or behavior pack ID.
pub const TRADING_ASSIST: &str = "mcs:trading";

/// Client-side presentation commands only Bedrock understands. Never delivered to Java.
#[derive(Debug, Clone)]
pub enum BedrockFeedback {
    /// Bind a screen to its exact station, not a recycled wire window ID.
    StonecutterOpened(crate::extension::ContainerId),
    /// The world default changed, not necessarily this player's own game mode.
    DefaultGameMode(GameMode),
    Hud { elements: Vec<i32>, reset: bool },
    Shake { intensity: f32, seconds: f32, rotational: bool, stop: bool },
    AimAssist { x: f32, y: f32, distance: f32, by_distance: bool, trading: bool },
    ClearAimAssist,
    /// Select or release the server-defined assisted first-person camera.
    AssistCamera(bool),
    Fog(Vec<String>),
    InputLocks(u32),
    Animation {
        entities: Vec<i32>,
        animation: String,
        next_state: String,
        blend_out_time: f32,
        stop_expression: String,
        controller: String,
    },
}

/// Java 26.3 SoundSource wire order, shared by /playsound and /stopsound.
pub fn sound_source_id(name: &str) -> Option<i32> {
    [
        "master", "music", "record", "weather", "block", "hostile", "neutral",
        "player", "ambient", "voice", "ui",
    ]
    .iter()
    .position(|&source| source == name)
    .map(|i| i as i32)
}

/// A change in what this player should see.
#[derive(Debug, Clone)]
pub enum ViewUpdate {
    /// A locator bar waypoint is tracked, updated or dropped (Java only; Bedrock has no packet
    /// for it in the supported protocols). `style` is the waypoint style asset id, `color` RGB.
    Waypoint {
        op: WaypointOp,
        id: Uuid,
        style: String,
        color: Option<u32>,
        position: WaypointPosition,
    },
    Difficulty(composter_world::Difficulty),
    /// The difficulty lock changed (difficulty_settings.locked); also sent on join while locked.
    DifficultyLocked(bool),
    /// The tick rate and whether the game is frozen (/tick), sent on join and when they change.
    TickingState {
        rate: f32,
        frozen: bool,
    },
    /// The ticks a frozen game still has to run (/tick step), sent on join and when it changes.
    TickingStep(u32),
    /// The answer to a [ClientAction::QueryBlockTag] or [ClientAction::QueryEntityTag]; None: no data.
    TagQuery {
        transaction_id: i32,
        tag: Option<composter_nbt::Tag>,
    },
    /// Bedrock's additional furnace settings, numbered in recipe book order.
    FurnaceOptions {
        book: u8,
        left_tab: u8,
        filtering: bool,
        layout: u8,
    },
    /// The recipe book settings as (open, filtering) of the crafting, furnace, blast furnace and smoker books.
    RecipeBookSettings([(bool, bool); 4]),
    /// An entity took damage: which damage type, from whom, and from where.
    DamageEvent {
        entity_id: i32,
        /// Registry key such as minecraft:fall.
        damage_type: &'static str,
        cause_id: Option<i32>,
        direct_id: Option<i32>,
        position: Option<[f64; 3]>,
    },
    /// A game rule changed (`/gamerule`): clients that mirror it are told.
    GameRule {
        rule: composter_world::gamerules::Rule,
        value: composter_world::gamerules::RuleValue,
    },
    /// The answer to a request for the game rule values (Java's rule editor): every rule.
    GameRuleValues(composter_world::gamerules::GameRules),
    /// Java only: `award_stats`, the changed statistics as `(stat type id, stat value id, count)`.
    Stats(Vec<(i32, i32, i32)>),
    SpawnPosition {
        dimension: Dimension,
        pos: composter_world::BlockPos,
        rotation: Rotation,
    },
    /// Always the first update.
    Join(JoinInfo),
    /// The server moved the player. The frontend handles any confirmation handshake
    /// and must drop client movement that predates the confirmation.
    Teleport {
        position: Position,
        rotation: Rotation,
    },
    /// A predicted walk was entirely rejected by world collision. The
    /// authoritative displacement for this frame is zero, not the client's delta.
    RejectedWalk {
        tick: u64,
        position: Position,
        rotation: Rotation,
        on_ground: bool,
    },
    /// The server changed the player's own velocity (knockback). Blocks per tick.
    Velocity(Velocity),
    /// The chunk the player's view is centred on changed.
    CenterChunk(ChunkPos),
    /// An immutable snapshot of a chunk to show. A view that needs many chunks (after a join or
    /// a long teleport) receives them over several ticks, nearest first.
    ChunkLoad(Arc<Chunk>),
    /// Java only: the biomes of a chunk the client already has changed (`/fillbiome`,
    /// `World.setBiome`); the client keeps its blocks and lighting and takes only the biomes.
    ChunkBiomes(Arc<Chunk>),
    /// New piston progress for a pending chunk snapshot, or completion for a viewer
    /// that first received the chunk during this motion.
    PistonChunkUpdate(Arc<Chunk>),
    ChunkUnload(ChunkPos),
    /// The effective view distance changed after join (in chunks). Sent before the chunk
    /// loads and unloads that follow from it.
    ViewDistance(u8),
    /// A system (chat) message.
    SystemMessage(String),
    /// A chat message of a player (Java: `player_chat`). Only sent when
    /// `CoreConfig::java_chat_packets` is on.
    PlayerChat {
        proof: Option<ChatProof>,
        sender: Uuid,
        name: String,
        message: String,
    },
    /// A command message in a chat type's format (Java: `disguised_chat`).
    DisguisedChat {
        kind: DisguisedKind,
        name: String,
        message: String,
    },
    /// Removes the message with this 256 byte signature from the client's chat (Java: `delete_chat`).
    DeleteChat(Vec<u8>),
    /// A message above the hotbar.
    ActionBar(String),
    /// A big title in the middle of the screen. Times in ticks.
    Title {
        title: String,
        subtitle: String,
        fade_in: u32,
        stay: u32,
        fade_out: u32,
    },
    /// `/title clear` (`reset: false`) or `/title reset`.
    TitleClear {
        reset: bool,
    },
    /// The scoreboard as the world has it now (objectives, scores, display slots, teams); a
    /// frontend sends its client the difference to what it showed before.
    Scoreboard(Arc<composter_world::scoreboard::Scoreboard>),
    /// `/transfer`: the client reconnects to another server.
    Transfer {
        host: String,
        port: u16,
    },
    /// `/stopsound`: `sound` empty stops every sound (of `source` when given).
    StopSound {
        source: Option<String>,
        sound: Option<String>,
    },
    /// Play a sound at a position. `sound` is a Java Edition sound event name such as
    /// `minecraft:entity.experience_orb.pickup`; a frontend that cannot map it drops it.
    Sound {
        sound: String,
        /// SoundSource ordinal, as for SoundEntity.
        source: i32,
        seed: i64,
        position: Position,
        volume: f32,
        pitch: f32,
    },
    /// `ClientboundSoundEntityPacket`: a sound that follows an entity (`Level.playSound(null,
    /// entity, ..)`). `source` is the `SoundSource` ordinal. `position` is where the entity
    /// was; a frontend without an entity-bound sound plays it there.
    SoundEntity {
        sound: String,
        source: i32,
        entity_id: i32,
        position: Position,
        volume: f32,
        pitch: f32,
        seed: i64,
    },
    PlayerListAdd(Vec<PlayerListEntry>),
    PlayerListRemove(Vec<Uuid>),
    BedrockSkin {
        uuid: Uuid,
        native: Arc<[u8]>,
        pixels: Option<Arc<Skin>>,
    },
    /// Game mode or display name of a listed player changed.
    PlayerListUpdate {
        uuid: Uuid,
        game_mode: GameMode,
        display_name: Option<String>,
    },
    /// Whether a player's head icon in the Java player list shows its hat layer.
    PlayerListHat {
        uuid: Uuid,
        show_hat: bool,
    },
    /// Text above and below the player list; empty strings clear it.
    PlayerListHeaderFooter {
        header: String,
        footer: String,
    },
    /// A form for a Bedrock client; `json` is the form definition.
    Form {
        id: u32,
        json: String,
    },
    /// An extension-only change to a currently visible mob on this connection.
    MobDisplay {
        entity_id: i32,
        change: MobDisplayOverride,
    },
    /// A toast pop-up (Bedrock).
    Toast {
        title: String,
        content: String,
    },
    /// A visible player plays an emote (Bedrock; Java clients ignore it).
    Emote {
        entity_id: i32,
        emote: String,
        ticks: u32,
    },
    /// A custom payload for a Java client (Bedrock has no equivalent and ignores it).
    PluginMessage {
        channel: String,
        data: Vec<u8>,
    },
    /// Asks a Java client to keep a cookie (Bedrock ignores it).
    StoreCookie {
        key: String,
        data: Vec<u8>,
    },
    /// Asks a Java client for a cookie; it answers with ClientAction::CookieResponse.
    RequestCookie {
        key: String,
    },
    /// The sidebar to show; `None` hides it. Always the complete new content.
    Sidebar(Option<Sidebar>),
    /// The commands the client may offer; always the complete list.
    Commands(Vec<CommandInfo>),
    /// The replacement span is measured in UTF-16 code units, matching Brigadier.
    CommandSuggestions {
        id: i32,
        start: i32,
        length: i32,
        matches: Vec<String>,
    },
    /// World time. `world_age` counts ticks since the world was created; `time_of_day` is the
    /// day time in ticks (0 = sunrise, 6000 = noon, 24000 per day, not wrapped). Sent at join,
    /// every 20 ticks, and whenever the time is set.
    Time {
        world_age: u64,
        time_of_day: u64,
        clock: composter_world::persist::ClockSettings,
    },
    /// The weather. `rain_level` and `thunder_level` are the smoothed levels in `0.0..=1.0`
    /// (they move by 0.01 per tick); `raining` is true while the rain level exceeds 0.2.
    /// Sent whenever one of the three changes, and at join while it rains. A frontend sends
    /// only what differs from the last update it handled (starting from clear weather).
    Weather {
        raining: bool,
        rain_level: f32,
        thunder_level: f32,
    },
    /// An entity entered this player's view. Never sent for the player's own entity. A player
    /// entity is always preceded by the [`ViewUpdate::PlayerListAdd`] that announced its profile.
    EntitySpawn(EntitySpawn),
    /// Entities that left this player's view or were removed from the world. A despawned
    /// entity may spawn again later.
    EntityDespawn(Vec<i32>),
    /// The absolute state of a visible entity, sent at most once per tick and only when it
    /// changed since the last tick (including server-side corrections). A frontend decides
    /// whether to encode this as a delta or an absolute position.
    EntityMove {
        entity_id: i32,
        position: Position,
        rotation: Rotation,
        on_ground: bool,
    },
    /// The velocity of a visible entity changed other than by its normal motion (an item was
    /// thrown or pushed). Blocks per tick.
    EntityVelocity {
        entity_id: i32,
        velocity: Velocity,
        /// Ground state when acceleration changed without a spatial update this tick.
        prediction_ground: Option<bool>,
    },
    /// A visible mob's health or age changed.
    EntityMobState {
        entity_id: i32,
        mob: MobState,
    },
    /// The complete passenger list of a visible vehicle (or mount) changed. The viewer's own
    /// entity id appears in the list when it rides.
    SetPassengers {
        vehicle: i32,
        passengers: Vec<i32>,
    },
    /// A lead from `entity_id` to `holder` (`None` removes it).
    Leash {
        entity_id: i32,
        holder: Option<i32>,
    },
    /// A pet's sitting and taming state and its collar colour (a dye id).
    TameState {
        entity_id: i32,
        sitting: bool,
        tamed: bool,
        collar: u8,
    },
    /// Java AbstractBoat synced-data booleans, sent only on transitions.
    BoatPaddles { entity_id: i32, left: bool, right: bool },
    /// The vehicle the player controls was moved by the server (a rejected `VehicleMove`).
    VehicleCorrection {
        position: Position,
        rotation: Rotation,
    },
    /// A visible end crystal's beam target changed (`EndCrystal.DATA_BEAM_TARGET`).
    CrystalBeam {
        entity_id: i32,
        beam_target: Option<composter_world::BlockPos>,
    },
    /// A visible item frame or painting changed (the framed item, its rotation).
    HangingUpdate {
        entity_id: i32,
        hanging: HangingSpawn,
    },
    /// The state of a map the player carries or sees in a frame.
    MapData(MapUpdate),
    /// Bedrock: structure containing the player, or an empty string on exit.
    CurrentStructureFeature(String),
    /// A boss bar (`ClientboundBossEventPacket`; the Bedrock `BossEvent` linked to the actor
    /// `entity_id`).
    BossBar {
        id: Uuid,
        /// The boss entity the bar belongs to (Bedrock links the bar to this actor).
        entity_id: i32,
        update: BossBarUpdate,
    },
    /// A visible entity swung an arm.
    EntitySwing {
        entity_id: i32,
        hand: Hand,
    },
    /// The synched data of a [`SpecialKind`] entity changed.
    SpecialData {
        entity_id: i32,
        data: SpecialSpawn,
    },
    /// Sent to everyone who sees the entity, and to the entity's own player.
    EntityStatus {
        entity_id: i32,
        status: EntityStatus,
    },
    /// Pose flags of a visible player changed.
    EntityFlags {
        entity_id: i32,
        sneaking: bool,
        sprinting: bool,
        /// Server-accepted swim pose, distinct from sprinting in shallow water.
        swimming: bool,
        /// The player glides with an elytra (`FALL_FLYING`).
        gliding: bool,
        /// The invisibility effect.
        invisible: bool,
        /// The glowing effect.
        glowing: bool,
        /// The player burns. Also sent for the player's own entity when this changes.
        on_fire: bool,
    },
    /// The radius or visual metadata of a visible area effect cloud changed.
    AreaEffectCloudRadius {
        entity_id: i32,
        radius: f32,
        /// None for radius-only updates.
        visual: Option<CloudVisual>,
    },
    /// The custom name of a visible entity that is not a mob or an armor stand changed (`DATA_CUSTOM_NAME`
    /// and `DATA_CUSTOM_NAME_VISIBLE`).
    EntityName {
        entity_id: i32,
        custom_name: Option<composter_nbt::Tag>,
        name_visible: bool,
    },
    /// A visible non-player, non-mob entity (a dropped item) started or stopped burning.
    EntityFire {
        entity_id: i32,
        on_fire: bool,
    },
    /// An explosion happened within 64 blocks (`ClientboundExplodePacket`). The destroyed
    /// blocks arrive as ordinary block changes. `knockback` is set for the player that was
    /// pushed (blocks per tick); `small` explosions show the small particle.
    Explosion {
        center: Position,
        radius: f32,
        block_count: u32,
        knockback: Option<Velocity>,
        small: bool,
        /// A wind charge burst (gust particles and sound, no block destruction).
        wind: bool,
    },
    /// Attribute modifiers of the player's own entity changed (Java only): each attribute is
    /// sent with its base value and its full modifier list `(id, amount, operation)`.
    AttributeModifiers {
        attributes: Vec<AttributeSnapshot>,
    },
    /// The player's own riptide spin attack started or ended (Bedrock sets
    /// `DAMAGENEARBYMOBS` on its own entity).
    SpinAttack {
        active: bool,
    },
    /// An item (named by its registry id, e.g. `minecraft:shield`) goes on cooldown for the
    /// given ticks (`ticks` 0 ends it).
    ItemCooldown {
        item: String,
        ticks: u32,
    },
    /// Java hit particles on the target entity.
    AttackEffect {
        target: i32,
        critical: bool,
        magic: bool,
    },
    /// The sweep attack particle of a sword (Java only: Bedrock plays it on the client).
    /// `direction` is the horizontal direction the attacker faces.
    SweepAttack {
        position: Position,
        direction: [f64; 2],
    },
    /// `/particle`: a particle effect (Java only; `id` is the particle registry id, `name` its
    /// registry name without namespace). `force` overrides the particle limiter.
    Particle {
        id: i32,
        name: &'static str,
        position: Position,
        delta: [f32; 3],
        speed: f32,
        count: i32,
        force: bool,
        /// The encoded particle options (/particle dust{...}): written after the id.
        options: Vec<u8>,
    },
    /// `/spectate`: the entity whose view a spectator sees (`None`: its own).
    Camera(Option<i32>),
    BedrockFeedback(BedrockFeedback),
    /// `/dialog show`: opens a dialog on the Java client, a registered one by its registry
    /// network id or an inline definition.
    ShowDialog {
        registered: Option<i32>,
        inline: Option<composter_nbt::Tag>,
    },
    /// `/dialog clear`: closes the dialog the Java client shows.
    ClearDialog,
    /// Java only: the player turns without moving (`/rotate`, `ClientboundPlayerRotationPacket`).
    PlayerRotation {
        yaw: f32,
        pitch: f32,
    },
    /// Java only: the player faces a point from its eyes (`/teleport ... facing`,
    /// `ClientboundPlayerLookAtPacket`).
    LookAt {
        x: f64,
        y: f64,
        z: f64,
    },
    /// Java only: removes the resource pack with this id, or every pushed pack
    /// (`ClientboundResourcePackPopPacket`).
    ResourcePackPop(Option<Uuid>),
    /// The data packs were reloaded: Java clients get the tags again (`update_tags`).
    TagsReloaded,
    /// Sends the Java client back to the configuration state (`start_configuration`), after
    /// which it joins the world again. Other editions ignore it.
    Reconfigure,
    /// `Player.addCustomChatCompletions` and friends: `action` 0 adds, 1 removes, 2 replaces the extra chat suggestions (Java).
    ChatCompletions {
        action: u8,
        entries: Vec<String>,
    },
    /// `Player.showDemoScreen`: the Java client shows the demo-mode welcome screen.
    DemoScreen,
    /// `/posteffect`: the post-processing effects the Java client applies, by identifier.
    PostEffects(Vec<String>),
    /// A visible player started or stopped using an item (drawing a bow, blocking with a
    /// shield ...). `using` is the hand; `blocking` is true while a shield is raised (after
    /// its 5 tick delay).
    EntityUse {
        entity_id: i32,
        using: Option<Hand>,
        blocking: bool,
        /// Riptide spin attack (`LIVING_ENTITY_FLAG_SPIN_ATTACK`).
        spinning: bool,
    },
    /// The synchronised state of a visible arrow or trident changed.
    /// What a fishing bobber shows besides its position: the entity it hangs on and whether a
    /// fish bites (`DATA_HOOKED_ENTITY`, `DATA_BITING`).
    FishingHook {
        entity_id: i32,
        hooked: Option<i32>,
        biting: bool,
    },
    ProjectileState {
        entity_id: i32,
        state: ProjectileStateData,
    },
    /// Visible skin layers for a player entity, including one's own entity.
    EntitySkinParts {
        entity_id: i32,
        parts: u8,
    },
    /// The parrots on a player's shoulders (`DATA_SHOULDER_PARROT_LEFT/RIGHT`): the variant of
    /// each, `None` for an empty shoulder.
    ShoulderParrots {
        entity_id: i32,
        left: Option<i32>,
        right: Option<i32>,
    },
    /// What a visible player holds or wears changed (`None` = nothing).
    EntityEquipment {
        entity_id: i32,
        slot: EquipmentSlot,
        item: Option<ItemStack>,
    },
    /// The stack of a visible item entity changed (stacks merged or partly picked up).
    EntityItem {
        entity_id: i32,
        stack: ItemStack,
    },
    /// `collector` picked up `count` items of item entity `item` (the fly-to-player animation).
    /// Sent to everyone who sees the item, including the collector itself (`collector` is then
    /// the player's own entity id). The despawn or `EntityItem` follows.
    ItemPickup {
        item: i32,
        collector: i32,
        count: u8,
    },
    /// A block in a chunk this player views changed (also sent to the player who caused it).
    BlockChange {
        pos: BlockPos,
        state: BlockState,
    },
    /// The landing visual for a falling block already tracked by the observer (Java).
    TransientBlock { pos: BlockPos, state: BlockState },
    /// Start a piston stroke while the viewer still sees the original blocks.
    /// The following block updates contain authoritative post-stroke states.
    PistonStroke {
        pos: BlockPos,
        piston: BlockState,
        facing: Face,
        extending: bool,
        leave_pushed_block: bool,
        /// Destination positions and carried states, including the extending head.
        moved: Arc<[(BlockPos, BlockState)]>,
        settled: Arc<[(BlockPos, BlockState)]>,
    },
    /// The crack overlay of a block being mined by `breaker` (an entity id). `stage` is
    /// `0..=9`; `None` removes the overlay. Not sent to the breaker itself.
    BlockBreakProgress {
        breaker: i32,
        pos: BlockPos,
        stage: Option<u8>,
    },
    /// A block was broken: particles and sound of `state` at `pos`. Not sent to the player who
    /// broke it (its client shows the effect itself).
    BlockBreakEffect {
        pos: BlockPos,
        state: BlockState,
    },
    /// A redstone torch burned out at this position (smoke and fizz).
    RedstoneTorchBurnout(BlockPos),
    /// A Java `LevelEvent` (sculk charge particles, shrieker particles); `kind` is the Java id.
    LevelEvent {
        kind: i32,
        pos: BlockPos,
        data: i32,
    },
    /// A chest-like block was opened by its first viewer or closed by its last (lid animation).
    ContainerLid {
        pos: BlockPos,
        state: BlockState,
        open: bool,
    },
    /// The block entity at `pos` has to be (re)sent: a sign whose text changed, a campfire
    /// whose food changed, a lectern whose page turned ... A frontend sends what its client
    /// needs and ignores kinds the client does not render from data.
    BlockEntity {
        pos: BlockPos,
        /// The block the entity belongs to (a hanging sign differs from a sign).
        state: BlockState,
        entity: Arc<composter_world::BlockEntity>,
    },
    /// A failed query still unblocks the editor. Never return Java NBT to Bedrock.
    StructureReadResult {
        name: String,
        query: bool,
        snapshot: Option<Arc<StructureSnapshot>>,
    },
    /// The server opens the reading screen of the written book in `hand` (`ClientboundOpenBookPacket`).
    OpenBook {
        hand: Hand,
    },
    /// The server asks the client to open the sign editor (`ClientboundOpenSignEditorPacket`).
    OpenSignEditor {
        pos: BlockPos,
        front: bool,
    },
    /// A block event (`ClientboundBlockEventPacket`): a bell shaking (`kind` 1, `data` the
    /// direction), a pot wobbling ...
    BlockEvent {
        pos: BlockPos,
        state: BlockState,
        kind: u8,
        data: u8,
    },
    /// A jukebox started (`playing`) or stopped a song. `song` is the id in the synchronised
    /// `minecraft:jukebox_song` registry and `sound` its Java sound event.
    Record {
        pos: BlockPos,
        playing: bool,
        song: i32,
        sound: String,
    },
    /// The light of this chunk changed; at most once per chunk and tick, after that tick's
    /// [`ViewUpdate::BlockChange`]s. The snapshot carries the new light arrays. A frontend
    /// that has the chunk resends its light (Java does, Bedrock ignores it).
    LightUpdate(Arc<Chunk>),
    /// The content of one of this player's slots changed (`None` = empty). The core sends this
    /// for every change, including those the player's own actions caused, so a frontend's
    /// mirror of the slots is always exact once the matching [`ViewUpdate::Synced`] arrived.
    SetSlot {
        slot: Slot,
        item: Option<ItemStack>,
    },
    /// Bedrock's transient item label, only for a successful pick.
    PickedItem { slot: u8, label: String },
    /// The selected hotbar slot was set or corrected by the server.
    HeldSlot(u8),
    /// The core opened a container window for the player (closing any earlier one). `items`
    /// holds the container's slots ([`ContainerKind::Generic`]: `rows * 9` entries; crafting
    /// table: empty, the grid starts empty). `pos` is the block the container belongs to, or
    /// `None` for a container that exists only as a window (created by a plugin).
    OpenContainer {
        kind: ContainerKind,
        title: String,
        pos: Option<BlockPos>,
        items: Vec<Option<ItemStack>>,
    },
    /// Sent right before the [`ViewUpdate::OpenContainer`] of a chest boat or container minecart:
    /// the window shows the inventory of that vehicle (Bedrock opens it as an entity container;
    /// Java ignores it). `boat`: a chest boat or raft, else a minecart (chest or hopper by the
    /// kind of the window).
    VehicleContainer {
        entity_id: i32,
        boat: bool,
    },
    /// Sent right before [`ViewUpdate::OpenContainer`] when opening real chest storage. A Bedrock
    /// frontend binds bundle edits to this identity when the window opens; it never goes on wire.
    BundleChest(crate::bundle_move::ChestSession),
    /// Data slots sent to viewers of the current furnace window.
    FurnaceProgress {
        burn: u32,
        burn_total: u32,
        cook: u32,
        cook_total: u32,
    },
    /// The offers of the open enchanting table window, and the seed the client needs to
    /// render the enchanting language hints.
    EnchantOptions {
        offers: [EnchantOption; 3],
        seed: i32,
    },
    /// The cost in levels of the result of the open anvil window.
    AnvilCost(i32),
    /// The data slot 0 of the open stonecutter, loom or smithing table menu (vanilla
    /// `ContainerSetData`): the selected recipe or pattern index (`-1` for none), or for the
    /// smithing table the "recipe error" flag (`0` or `1`).
    StationData(i32),
    /// Data slot `index` of the open window changed (`ClientboundContainerSetDataPacket`):
    /// the beacon's levels (0), primary (1) and secondary (2) effect, or the crafter's slot
    /// states (`0..9`, 1 = disabled) and triggered flag (9).
    MenuData {
        index: u8,
        value: i32,
    },
    /// The offers and levels of the open merchant window.
    MerchantOffers(MerchantInfo),
    /// Data slots sent to viewers of the current brewing stand window.
    BrewingProgress {
        brew_time: u32,
        total_brew_time: u32,
        fuel: u32,
        total_fuel: u32,
    },
    /// The player's own mob effect was added or changed (`Update Mob Effect`).
    EffectUpdate(EffectInstance),
    /// The player's own mob effect (registry id) ended or was removed.
    EffectRemoved(u8),
    /// The player's maximum health (health boost) and absorption hearts. Sent at join and
    /// whenever either changes.
    HealthExtras {
        max_health: f32,
        absorption: f32,
    },
    /// The core closed the player's container window.
    CloseContainer,
    /// The player's own health (`0.0..=MAX_HEALTH`), food level and saturation.
    Health {
        health: f32,
        food: u8,
        saturation: f32,
    },
    /// The player's own experience: `progress` (`0.0..1.0`) fills the bar towards the next
    /// `level`; `total` is the sum of all points collected. Sent at join, after every change
    /// (at most once per tick) and after a respawn.
    Experience {
        progress: f32,
        level: i32,
        total: i32,
    },
    /// The player's own score (`Player.getScore`), shown on the death screen.
    Score(i32),
    /// `Entity.DATA_TICKS_FROZEN` of a visible entity (also sent for the player's own entity).
    /// Java only: Bedrock has no frozen-ticks mechanism in the protocol crate yet.
    TicksFrozen {
        entity_id: i32,
        ticks: i32,
    },
    /// The player's own air supply, in ticks. It can be negative between drowning hits.
    AirSupply {
        ticks: i16,
        max_ticks: i16,
    },
    /// `ClientboundPlayerCombatEnterPacket`: the player started fighting a living entity.
    CombatEnter,
    /// `ClientboundPlayerCombatEndPacket`: the combat lasted `duration` ticks.
    CombatEnd {
        duration: i32,
    },
    /// The player died; `message` is the death message for its death screen. `Health` with
    /// 0 health precedes it. The player stays dead until [`ClientAction::Respawn`].
    Died {
        message: String,
    },
    /// The player respawned at `position`: full health, the client leaves the death screen.
    /// Chunk and entity updates around the new position follow as usual.
    Respawn {
        position: Position,
        rotation: Rotation,
        /// The current effective compass target, even for a personal bed.
        spawn_dimension: Dimension,
        spawn: (i32, i32, i32),
        spawn_rotation: Rotation,
    },
    /// The player left the End through the exit portal (`GameEvent.WIN_GAME`): the client rolls
    /// the credits when `credits` (first time), then asks to respawn with
    /// [`ClientAction::Respawn`], which brings it to its respawn point.
    WinGame {
        credits: bool,
    },
    /// A visible player (or the player itself) lies in a bed (`Some(bed)`: the head block) or
    /// got up again (`None`). Java: pose and sleeping position metadata; Bedrock: the sleeping
    /// player flag and the bed position metadata. Getting up also plays the wake-up animation.
    EntitySleeping {
        entity_id: i32,
        bed: Option<composter_world::BlockPos>,
    },
    /// The respawn block of the player is gone or obstructed (`NO_RESPAWN_BLOCK_AVAILABLE`):
    /// the client shows "You have no home bed or charged respawn anchor, or it was obstructed".
    NoRespawnBlock,
    /// The world border of the player's dimension changed or must be (re)initialised.
    /// Bedrock has no border: that frontend ignores it (the core still enforces the border).
    Border(BorderUpdate),
    /// The player moved to another dimension (a portal, a command, or a respawn there). The
    /// client forgets its world: every `ChunkLoad`, entity and light update sent so far is void.
    /// Chunks and entities of the new dimension follow as usual. The frontend encodes the
    /// chunks that follow for this dimension.
    ChangeDimension(DimensionChange),
    /// The player's own game mode changed, with the resulting flight state.
    GameMode(GameMode, bool),
    /// The server accepted a change to the player's flight state.
    Flying(bool),
    /// The player's operator status changed.
    Op(bool),
    /// The permission level (0..=4) the player now has (`op-permission-level` for an operator).
    PermissionLevel(u8),
    /// The player finished using (eating) the item in its hand; the `SetSlot` and `Health`
    /// changes precede this.
    ItemUseFinished { item: u32, drinks: bool },
    /// Answer to [`ClientAction::Sync`], sent after the updates caused by earlier actions.
    Synced(u64),
    /// Authoritative recipe decision after all inventory updates for the tick were queued.
    CraftRecipeResult {
        request_id: i32,
        accepted: bool,
    },
    /// Initial or incremental list of recipe-book discoveries. The boolean marks a highlighted entry.
    RecipeBookAdd {
        recipes: Vec<(String, bool)>,
        initial: bool,
    },
    RecipeBookRemove(Vec<String>),
    /// Java recipe placement lacked ingredients; show the selected input pattern.
    PlaceGhostRecipe(String),
    /// The recipe tables changed at run time (Bukkit addRecipe, removeRecipe, clearRecipes, resetRecipes): Java
    /// forgets the recipe book displays with these ids and gets UPDATE_RECIPES again, Bedrock gets the crafting data
    /// again.
    RecipesChanged {
        removed_displays: Vec<u32>,
    },
    /// A mob effect shown for another entity (Bukkit sendPotionEffectChange): nothing changes on the server.
    EntityEffect {
        entity: i32,
        effect: EffectInstance,
    },
    EntityEffectRemoved {
        entity: i32,
        effect: u8,
    },
    /// Java only: the links of the pause screen: the known link type (0..=9) or None for a custom label, the
    /// label text and the URL.
    ServerLinks(Vec<(Option<u8>, String, String)>),
    /// Java only: asks the client to load a resource pack.
    ResourcePack {
        id: Uuid,
        url: String,
        hash: String,
        required: bool,
        prompt: Option<String>,
    },
    /// Java only: `update_advancements`. Ids have no namespace; the frontend looks the display
    /// data up in `composter_data::datapack`.
    Advancements {
        /// The client forgets everything it knows first.
        reset: bool,
        /// Newly visible advancements with their screen position.
        added: Vec<AdvancementNode>,
        removed: Vec<String>,
        /// Per advancement, every criterion with the time it was obtained (epoch milliseconds).
        #[allow(clippy::type_complexity)]
        progress: Vec<(String, Vec<(String, Option<i64>)>)>,
    },
    /// Java only: `select_advancements_tab` (the root advancement whose tab is shown).
    SelectAdvancementTab(Option<String>),
    /// The core removed the player. No further updates follow.
    Disconnect {
        reason: String,
    },
}
