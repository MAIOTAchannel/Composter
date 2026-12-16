//! `StartGame` and its builder.

use super::PacketBody;
use super::resource_pack::Experiment;
use crate::codec::{BlockPos, Reader, Vec3, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;
use composter_nbt::Compound;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GameRuleValue {
    Bool(bool),
    /// A fixed little-endian 32-bit value on the wire (gophertunnel `GameRule`; Cloudburst
    /// `StartGameSerializer_v2168`/`v2225` use `writeGameRule`, i.e. `writeIntLE`). The varint
    /// form existed only in the v924 `InStartGame` helper and is not used by these versions.
    Int(i32),
    Float(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct GameRule {
    pub name: String,
    pub editable: bool,
    pub value: GameRuleValue,
}

impl GameRule {
    pub fn bool(name: &str, value: bool) -> Self {
        Self {
            name: name.to_owned(),
            editable: true,
            value: GameRuleValue::Bool(value),
        }
    }

    fn encode(&self, w: &mut Writer) {
        w.string(&self.name);
        w.bool(self.editable);
        match self.value {
            GameRuleValue::Bool(b) => {
                w.var_u32(1);
                w.bool(b);
            }
            GameRuleValue::Int(i) => {
                w.var_u32(2);
                w.i32(i);
            }
            GameRuleValue::Float(f) => {
                w.var_u32(3);
                w.f32(f);
            }
        }
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let name = r.string()?;
        let editable = r.bool()?;
        let value = match r.var_u32()? {
            1 => GameRuleValue::Bool(r.bool()?),
            2 => GameRuleValue::Int(r.i32()?),
            3 => GameRuleValue::Float(r.f32()?),
            other => {
                return Err(ProtocolError::InvalidValue {
                    what: "game rule type",
                    value: i64::from(other),
                });
            }
        };
        Ok(Self {
            name,
            editable,
            value,
        })
    }
}

/// Client-side game rules changed during play.
#[derive(Debug, Clone, PartialEq)]
pub struct GameRulesChanged {
    pub rules: Vec<GameRule>,
}
impl PacketBody for GameRulesChanged {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.rules, |w, g| g.encode(w));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            rules: r.array_with(3, GameRule::decode)?,
        })
    }
}

/// A custom (data-driven) block definition. Vanilla blocks are never listed here.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockEntry {
    pub name: String,
    pub properties: Compound,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GatheringJoinInfo {
    pub experience_id: Uuid,
    pub experience_name: String,
    pub experience_world_id: Option<Uuid>,
    pub experience_world_name: Option<String>,
    pub creator_id: String,
    pub target_id: Option<Uuid>,
    pub scenario_id: Option<String>,
    pub server_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StoreEntryPointInfo {
    pub store_id: String,
    pub store_name: String,
}

/// Optional "join information" block at the end of `StartGame`; leave it `None` for a plain server.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerJoinInformation {
    pub gathering: Option<GatheringJoinInfo>,
    pub store_entry_point: Option<StoreEntryPointInfo>,
    /// `Some(None)` is "presence info without a rich presence id".
    pub presence: Option<Option<String>>,
    /// Only on the wire from 2259: whether chat is managed.
    pub managed_chat: Option<bool>,
}

impl ServerJoinInformation {
    fn encode(&self, w: &mut Writer, v: ProtocolVersion) {
        w.optional(&self.gathering, |w, g| {
            w.uuid(&g.experience_id);
            w.string(&g.experience_name);
            w.optional(&g.experience_world_id, |w, u| w.uuid(u));
            w.optional(&g.experience_world_name, |w, s| w.string(s));
            w.string(&g.creator_id);
            w.optional(&g.target_id, |w, u| w.uuid(u));
            w.optional(&g.scenario_id, |w, s| w.string(s));
            w.optional(&g.server_id, |w, s| w.string(s));
        });
        w.optional(&self.store_entry_point, |w, s| {
            w.string(&s.store_id);
            w.string(&s.store_name);
        });
        w.optional(&self.presence, |w, p| {
            w.optional(p, |w, s| w.string(s));
        });
        if v.at_least(ProtocolVersion::V2259) {
            w.optional(&self.managed_chat, |w, b| w.bool(*b));
        }
    }

    fn decode(r: &mut Reader<'_>, v: ProtocolVersion) -> Result<Self> {
        let gathering = r.optional(|r| {
            Ok(GatheringJoinInfo {
                experience_id: r.uuid()?,
                experience_name: r.string()?,
                experience_world_id: r.optional(|r| r.uuid())?,
                experience_world_name: r.optional(|r| r.string())?,
                creator_id: r.string()?,
                target_id: r.optional(|r| r.uuid())?,
                scenario_id: r.optional(|r| r.string())?,
                server_id: r.optional(|r| r.string())?,
            })
        })?;
        let store_entry_point = r.optional(|r| {
            Ok(StoreEntryPointInfo {
                store_id: r.string()?,
                store_name: r.string()?,
            })
        })?;
        let presence = r.optional(|r| r.optional(|r| r.string()))?;
        let managed_chat = if v.at_least(ProtocolVersion::V2259) {
            r.optional(|r| r.bool())?
        } else {
            None
        };
        Ok(Self {
            gathering,
            store_entry_point,
            presence,
            managed_chat,
        })
    }
}

/// Game mode ids as used by `player_game_mode` / `world_game_mode`.
pub mod game_mode {
    pub const SURVIVAL: i32 = 0;
    pub const CREATIVE: i32 = 1;
    pub const ADVENTURE: i32 = 2;
    pub const SURVIVAL_VIEWER: i32 = 3;
    pub const CREATIVE_VIEWER: i32 = 4;
    pub const DEFAULT: i32 = 5;
    pub const SPECTATOR: i32 = 6;
}

/// The packet that puts the client into the world. Field order is the wire order.
#[derive(Debug, Clone, PartialEq)]
pub struct StartGame {
    pub entity_unique_id: i64,
    pub entity_runtime_id: u64,
    pub player_game_mode: i32,
    pub player_position: Vec3,
    pub pitch: f32,
    pub yaw: f32,
    pub world_seed: i64,
    pub spawn_biome_type: i16,
    pub user_defined_biome_name: String,
    /// 0 overworld, 1 nether, 2 end.
    pub dimension: i32,
    /// 0 legacy, 1 infinite, 2 flat, 3 nether, 4 end, 5 void.
    pub generator: i32,
    pub world_game_mode: i32,
    pub hardcore: bool,
    pub difficulty: i32,
    pub world_spawn: BlockPos,
    pub achievements_disabled: bool,
    pub editor_world_type: i32,
    pub created_in_editor: bool,
    pub exported_from_editor: bool,
    pub editor_level_migration_version: i8,
    pub day_cycle_lock_time: i32,
    pub education_edition_offer: u32,
    pub education_features_enabled: bool,
    pub education_product_id: String,
    pub rain_level: f32,
    pub lightning_level: f32,
    pub confirmed_platform_locked_content: bool,
    pub multiplayer_game: bool,
    pub lan_broadcast_enabled: bool,
    pub xbl_broadcast_mode: i32,
    pub platform_broadcast_mode: i32,
    pub commands_enabled: bool,
    pub texture_pack_required: bool,
    pub game_rules: Vec<GameRule>,
    pub experiments: Vec<Experiment>,
    pub experiments_previously_toggled: bool,
    pub bonus_chest_enabled: bool,
    pub start_with_map_enabled: bool,
    /// 0 visitor, 1 member, 2 operator, 3 custom.
    pub player_permissions: u8,
    pub server_chunk_tick_radius: i32,
    pub has_locked_behaviour_pack: bool,
    pub has_locked_texture_pack: bool,
    pub from_locked_world_template: bool,
    pub msa_gamer_tags_only: bool,
    pub from_world_template: bool,
    pub world_template_settings_locked: bool,
    pub only_spawn_v1_villagers: bool,
    pub persona_disabled: bool,
    pub custom_skins_disabled: bool,
    pub emote_chat_muted: bool,
    pub base_game_version: String,
    pub limited_world_width: i32,
    pub limited_world_depth: i32,
    pub new_nether: bool,
    pub education_shared_resource_button_name: String,
    pub education_shared_resource_link_uri: String,
    pub force_experimental_gameplay: Option<bool>,
    pub chat_restriction_level: u8,
    pub disable_player_interactions: bool,
    pub server_editor_connection_policy: i32,
    pub allow_anonymous_block_drops_in_editor_worlds: bool,
    pub level_id: String,
    pub world_name: String,
    pub template_content_identity: String,
    pub trial: bool,
    /// Rewind history size in ticks (0 disables server-side rewind).
    pub rewind_history_size: i32,
    pub server_authoritative_block_breaking: bool,
    pub time: i64,
    pub enchantment_seed: i32,
    pub custom_blocks: Vec<BlockEntry>,
    pub multiplayer_correlation_id: String,
    pub server_authoritative_inventory: bool,
    pub game_version: String,
    pub property_data: Compound,
    pub server_block_state_checksum: u64,
    pub world_template_id: Uuid,
    pub client_side_generation: bool,
    /// `true`: block runtime ids are the hashes of [`crate::blocks`], not palette indices.
    pub use_block_network_id_hashes: bool,
    pub server_authoritative_sound: bool,
    pub server_join_information: Option<ServerJoinInformation>,
    pub server_id: String,
    pub scenario_id: String,
    pub world_id: String,
    pub owner_id: String,
}

impl PacketBody for StartGame {
    fn encode(&self, w: &mut Writer, v: ProtocolVersion) -> Result<()> {
        w.var_i64(self.entity_unique_id);
        w.var_u64(self.entity_runtime_id);
        w.var_i32(self.player_game_mode);
        w.vec3(self.player_position);
        w.f32(self.pitch);
        w.f32(self.yaw);
        w.i64(self.world_seed);
        w.i16(self.spawn_biome_type);
        w.string(&self.user_defined_biome_name);
        w.var_i32(self.dimension);
        w.var_i32(self.generator);
        w.var_i32(self.world_game_mode);
        w.bool(self.hardcore);
        w.var_i32(self.difficulty);
        w.block_pos(self.world_spawn);
        w.bool(self.achievements_disabled);
        w.var_i32(self.editor_world_type);
        w.bool(self.created_in_editor);
        w.bool(self.exported_from_editor);
        w.i8(self.editor_level_migration_version);
        w.var_i32(self.day_cycle_lock_time);
        w.var_u32(self.education_edition_offer);
        w.bool(self.education_features_enabled);
        w.string(&self.education_product_id);
        w.f32(self.rain_level);
        w.f32(self.lightning_level);
        w.bool(self.confirmed_platform_locked_content);
        w.bool(self.multiplayer_game);
        w.bool(self.lan_broadcast_enabled);
        w.var_i32(self.xbl_broadcast_mode);
        w.var_i32(self.platform_broadcast_mode);
        w.bool(self.commands_enabled);
        w.bool(self.texture_pack_required);
        w.array_with(&self.game_rules, |w, g| g.encode(w));
        w.u32(self.experiments.len() as u32);
        for e in &self.experiments {
            e.encode(w);
        }
        w.bool(self.experiments_previously_toggled);
        w.bool(self.bonus_chest_enabled);
        w.bool(self.start_with_map_enabled);
        w.u8(self.player_permissions);
        w.i32(self.server_chunk_tick_radius);
        w.bool(self.has_locked_behaviour_pack);
        w.bool(self.has_locked_texture_pack);
        w.bool(self.from_locked_world_template);
        w.bool(self.msa_gamer_tags_only);
        w.bool(self.from_world_template);
        w.bool(self.world_template_settings_locked);
        w.bool(self.only_spawn_v1_villagers);
        w.bool(self.persona_disabled);
        w.bool(self.custom_skins_disabled);
        w.bool(self.emote_chat_muted);
        w.string(&self.base_game_version);
        w.i32(self.limited_world_width);
        w.i32(self.limited_world_depth);
        w.bool(self.new_nether);
        w.string(&self.education_shared_resource_button_name);
        w.string(&self.education_shared_resource_link_uri);
        w.optional(&self.force_experimental_gameplay, |w, b| w.bool(*b));
        w.u8(self.chat_restriction_level);
        w.bool(self.disable_player_interactions);
        w.var_i32(self.server_editor_connection_policy);
        w.bool(self.allow_anonymous_block_drops_in_editor_worlds);
        w.string(&self.level_id);
        w.string(&self.world_name);
        w.string(&self.template_content_identity);
        w.bool(self.trial);
        w.var_i32(self.rewind_history_size);
        w.bool(self.server_authoritative_block_breaking);
        w.i64(self.time);
        w.var_i32(self.enchantment_seed);
        w.count(self.custom_blocks.len());
        for b in &self.custom_blocks {
            w.string(&b.name);
            w.nbt_compound(&b.properties)?;
        }
        w.string(&self.multiplayer_correlation_id);
        w.bool(self.server_authoritative_inventory);
        w.string(&self.game_version);
        w.nbt_compound(&self.property_data)?;
        w.u64(self.server_block_state_checksum);
        w.uuid(&self.world_template_id);
        w.bool(self.client_side_generation);
        w.bool(self.use_block_network_id_hashes);
        w.bool(self.server_authoritative_sound);
        w.optional(&self.server_join_information, |w, s| s.encode(w, v));
        w.string(&self.server_id);
        w.string(&self.scenario_id);
        w.string(&self.world_id);
        w.string(&self.owner_id);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, v: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_unique_id: r.var_i64()?,
            entity_runtime_id: r.var_u64()?,
            player_game_mode: r.var_i32()?,
            player_position: r.vec3()?,
            pitch: r.f32()?,
            yaw: r.f32()?,
            world_seed: r.i64()?,
            spawn_biome_type: r.i16()?,
            user_defined_biome_name: r.string()?,
            dimension: r.var_i32()?,
            generator: r.var_i32()?,
            world_game_mode: r.var_i32()?,
            hardcore: r.bool()?,
            difficulty: r.var_i32()?,
            world_spawn: r.block_pos()?,
            achievements_disabled: r.bool()?,
            editor_world_type: r.var_i32()?,
            created_in_editor: r.bool()?,
            exported_from_editor: r.bool()?,
            editor_level_migration_version: r.i8()?,
            day_cycle_lock_time: r.var_i32()?,
            education_edition_offer: r.var_u32()?,
            education_features_enabled: r.bool()?,
            education_product_id: r.string()?,
            rain_level: r.f32()?,
            lightning_level: r.f32()?,
            confirmed_platform_locked_content: r.bool()?,
            multiplayer_game: r.bool()?,
            lan_broadcast_enabled: r.bool()?,
            xbl_broadcast_mode: r.var_i32()?,
            platform_broadcast_mode: r.var_i32()?,
            commands_enabled: r.bool()?,
            texture_pack_required: r.bool()?,
            game_rules: r.array_with(3, GameRule::decode)?,
            experiments: {
                let n = r.count_u32(2)?;
                let mut out = crate::codec::vec_for_count(n);
                for _ in 0..n {
                    out.push(Experiment::decode(r)?);
                }
                out
            },
            experiments_previously_toggled: r.bool()?,
            bonus_chest_enabled: r.bool()?,
            start_with_map_enabled: r.bool()?,
            player_permissions: r.u8()?,
            server_chunk_tick_radius: r.i32()?,
            has_locked_behaviour_pack: r.bool()?,
            has_locked_texture_pack: r.bool()?,
            from_locked_world_template: r.bool()?,
            msa_gamer_tags_only: r.bool()?,
            from_world_template: r.bool()?,
            world_template_settings_locked: r.bool()?,
            only_spawn_v1_villagers: r.bool()?,
            persona_disabled: r.bool()?,
            custom_skins_disabled: r.bool()?,
            emote_chat_muted: r.bool()?,
            base_game_version: r.string()?,
            limited_world_width: r.i32()?,
            limited_world_depth: r.i32()?,
            new_nether: r.bool()?,
            education_shared_resource_button_name: r.string()?,
            education_shared_resource_link_uri: r.string()?,
            force_experimental_gameplay: r.optional(|r| r.bool())?,
            chat_restriction_level: r.u8()?,
            disable_player_interactions: r.bool()?,
            server_editor_connection_policy: r.var_i32()?,
            allow_anonymous_block_drops_in_editor_worlds: r.bool()?,
            level_id: r.string()?,
            world_name: r.string()?,
            template_content_identity: r.string()?,
            trial: r.bool()?,
            rewind_history_size: r.var_i32()?,
            server_authoritative_block_breaking: r.bool()?,
            time: r.i64()?,
            enchantment_seed: r.var_i32()?,
            custom_blocks: r.array_with(2, |r| {
                Ok(BlockEntry {
                    name: r.string()?,
                    properties: r.nbt_compound()?,
                })
            })?,
            multiplayer_correlation_id: r.string()?,
            server_authoritative_inventory: r.bool()?,
            game_version: r.string()?,
            property_data: r.nbt_compound()?,
            server_block_state_checksum: r.u64()?,
            world_template_id: r.uuid()?,
            client_side_generation: r.bool()?,
            use_block_network_id_hashes: r.bool()?,
            server_authoritative_sound: r.bool()?,
            server_join_information: r.optional(|r| ServerJoinInformation::decode(r, v))?,
            server_id: r.string()?,
            scenario_id: r.string()?,
            world_id: r.string()?,
            owner_id: r.string()?,
        })
    }
}

/// Builder for a plain, non-editor, non-education world. Everything not listed keeps a sane default.
///
/// Defaults: overworld, "infinite" generator, normal difficulty, member permissions, commands on,
/// no achievements, client-side chunk generation off, hashed block network ids, server-authoritative
/// block breaking and inventory, rewind history 0, vanilla game rules `locatorBar` off.
#[derive(Debug, Clone)]
pub struct StartGameBuilder {
    inner: StartGame,
}

impl StartGameBuilder {
    /// `runtime_id` is the entity id the client uses for itself (unique id is set to the same).
    pub fn new(runtime_id: u64) -> Self {
        let inner = StartGame {
            entity_unique_id: runtime_id as i64,
            entity_runtime_id: runtime_id,
            player_game_mode: game_mode::CREATIVE,
            player_position: Vec3::new(0.0, 64.0, 0.0),
            pitch: 0.0,
            yaw: 0.0,
            world_seed: 0,
            spawn_biome_type: 0,
            user_defined_biome_name: String::new(),
            dimension: 0,
            generator: 1,
            world_game_mode: game_mode::CREATIVE,
            hardcore: false,
            difficulty: 2,
            world_spawn: BlockPos { x: 0, y: 64, z: 0 },
            achievements_disabled: true,
            editor_world_type: 0,
            created_in_editor: false,
            exported_from_editor: false,
            editor_level_migration_version: 0,
            day_cycle_lock_time: 0,
            education_edition_offer: 0,
            education_features_enabled: false,
            education_product_id: String::new(),
            rain_level: 0.0,
            lightning_level: 0.0,
            confirmed_platform_locked_content: false,
            multiplayer_game: true,
            lan_broadcast_enabled: true,
            xbl_broadcast_mode: 0,
            platform_broadcast_mode: 0,
            commands_enabled: true,
            texture_pack_required: false,
            game_rules: vec![GameRule::bool("locatorBar", false)],
            experiments: Vec::new(),
            experiments_previously_toggled: false,
            bonus_chest_enabled: false,
            start_with_map_enabled: false,
            player_permissions: 1,
            server_chunk_tick_radius: 4,
            has_locked_behaviour_pack: false,
            has_locked_texture_pack: false,
            from_locked_world_template: false,
            msa_gamer_tags_only: false,
            from_world_template: false,
            world_template_settings_locked: false,
            only_spawn_v1_villagers: false,
            persona_disabled: false,
            custom_skins_disabled: false,
            emote_chat_muted: false,
            base_game_version: String::new(),
            limited_world_width: 0,
            limited_world_depth: 0,
            new_nether: true,
            education_shared_resource_button_name: String::new(),
            education_shared_resource_link_uri: String::new(),
            force_experimental_gameplay: None,
            chat_restriction_level: 0,
            disable_player_interactions: false,
            server_editor_connection_policy: 0,
            allow_anonymous_block_drops_in_editor_worlds: false,
            level_id: String::new(),
            world_name: "world".to_owned(),
            template_content_identity: String::new(),
            trial: false,
            rewind_history_size: 0,
            server_authoritative_block_breaking: true,
            time: 0,
            enchantment_seed: 0,
            custom_blocks: Vec::new(),
            multiplayer_correlation_id: String::new(),
            server_authoritative_inventory: true,
            game_version: String::new(),
            property_data: Compound::new(),
            server_block_state_checksum: 0,
            world_template_id: Uuid::nil(),
            client_side_generation: false,
            use_block_network_id_hashes: true,
            server_authoritative_sound: false,
            server_join_information: None,
            server_id: String::new(),
            scenario_id: String::new(),
            world_id: String::new(),
            owner_id: String::new(),
        };
        Self { inner }
    }

    /// Both the player's and the world's game mode.
    pub fn game_mode(mut self, mode: i32) -> Self {
        self.inner.player_game_mode = mode;
        self.inner.world_game_mode = mode;
        self
    }

    pub fn player_game_mode(mut self, mode: i32) -> Self {
        self.inner.player_game_mode = mode;
        self
    }

    /// Player position (eye height is *not* added here; Bedrock expects the position the client
    /// stands at plus 1.62 for players) and the world spawn point.
    pub fn position(mut self, position: Vec3) -> Self {
        self.inner.player_position = position;
        self
    }

    pub fn rotation(mut self, pitch: f32, yaw: f32) -> Self {
        self.inner.pitch = pitch;
        self.inner.yaw = yaw;
        self
    }

    pub fn world_spawn(mut self, spawn: BlockPos) -> Self {
        self.inner.world_spawn = spawn;
        self
    }

    pub fn seed(mut self, seed: i64) -> Self {
        self.inner.world_seed = seed;
        self
    }

    pub fn world_name(mut self, name: impl Into<String>) -> Self {
        self.inner.world_name = name.into();
        self
    }

    pub fn time(mut self, time: i64) -> Self {
        self.inner.time = time;
        self
    }

    pub fn difficulty(mut self, difficulty: i32) -> Self {
        self.inner.difficulty = difficulty;
        self
    }

    pub fn hardcore(mut self, hardcore: bool) -> Self {
        self.inner.hardcore = hardcore;
        self
    }

    pub fn dimension(mut self, dimension: i32) -> Self {
        self.inner.dimension = dimension;
        self
    }

    pub fn flat_world(mut self) -> Self {
        self.inner.generator = 2;
        self
    }

    pub fn game_rule(mut self, rule: GameRule) -> Self {
        self.inner.game_rules.retain(|g| g.name != rule.name);
        self.inner.game_rules.push(rule);
        self
    }

    pub fn server_authoritative_inventory(mut self, on: bool) -> Self {
        self.inner.server_authoritative_inventory = on;
        self
    }

    pub fn multiplayer_correlation_id(mut self, id: impl Into<String>) -> Self {
        self.inner.multiplayer_correlation_id = id.into();
        self
    }

    /// Finish: fills the version strings from `version` (`base_game_version`, `game_version`).
    pub fn build(self, version: ProtocolVersion) -> StartGame {
        let mut p = self.inner;
        p.base_game_version = version.game_version().to_owned();
        p.game_version = version.game_version().to_owned();
        p
    }
}

impl StartGame {
    pub fn builder(runtime_id: u64) -> StartGameBuilder {
        StartGameBuilder::new(runtime_id)
    }
}
