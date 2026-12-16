//! Decode a serverbound `(state, id, body)` into a typed enum.

use crate::codec::DecodeError;
use crate::generated::packet_ids as ids;
use crate::packets::{Packet, State, configuration, handshake, login, play, status};

/// Any serverbound packet this crate knows. Packets with another ID in the same state are
/// returned as [`ServerboundPacket::Unknown`] so the caller can skip them (their body was
/// already delimited by the frame layer).
#[derive(Debug, Clone, PartialEq)]
pub enum ServerboundPacket {
    Intention(handshake::Intention),

    StatusRequest(status::StatusRequest),
    PingRequest(status::PingRequest),

    LoginHello(login::LoginHello),
    LoginEncryptionResponse(login::EncryptionResponse),
    LoginCustomQueryAnswer(login::LoginCustomQueryAnswer),
    LoginAcknowledged(login::LoginAcknowledged),
    LoginCookieResponse(login::CookieResponse),

    ConfigClientInformation(configuration::serverbound::ClientInformationPacket),
    ConfigCustomPayload(configuration::serverbound::CustomPayload),
    ConfigCookieResponse(configuration::serverbound::CookieResponse),
    ConfigSelectKnownPacks(configuration::serverbound::SelectKnownPacks),
    ConfigFinishConfiguration(configuration::serverbound::FinishConfiguration),
    ConfigKeepAlive(configuration::serverbound::KeepAlive),
    ConfigPong(configuration::serverbound::Pong),
    ConfigResourcePack(configuration::serverbound::ResourcePackResponse),
    ConfigCustomClickAction(configuration::serverbound::CustomClickAction),
    ConfigAcceptCodeOfConduct(configuration::serverbound::AcceptCodeOfConduct),

    PlayAcceptTeleportation(play::serverbound::AcceptTeleportation),
    PlayMovePlayerPos(play::serverbound::MovePlayerPos),
    PlayMovePlayerPosRot(play::serverbound::MovePlayerPosRot),
    PlayMovePlayerRot(play::serverbound::MovePlayerRot),
    PlayMovePlayerStatusOnly(play::serverbound::MovePlayerStatusOnly),
    PlayKeepAlive(play::serverbound::KeepAlive),
    PlayConfigurationAcknowledged(play::serverbound::ConfigurationAcknowledged),
    PlayPingRequest(play::serverbound::PingRequest),
    PlayPong(play::serverbound::Pong),
    PlaySetGameRule(play::serverbound::SetGameRule),
    PlayChat(play::serverbound::Chat),
    PlayClientTickEnd(play::serverbound::ClientTickEnd),
    PlayPlayerLoaded(play::serverbound::PlayerLoaded),
    PlayPunch(play::serverbound::Punch),
    PlayChunkBatchReceived(play::serverbound::ChunkBatchReceived),
    PlayClientInformation(play::serverbound::ClientInformationPacket),
    PlayCustomPayload(play::serverbound::CustomPayload),
    PlayCookieResponse(play::serverbound::CookieResponse),
    PlayPlayerAction(play::serverbound::PlayerAction),
    PlayUseItemOn(play::serverbound::UseItemOn),
    PlayChangeGameMode(play::serverbound::ChangeGameMode),
    PlayTeleportToEntity(play::serverbound::TeleportToEntity),
    PlayPickItemFromEntity(play::serverbound::PickItemFromEntity),
    PlayPickItemFromBlock(play::serverbound::PickItemFromBlock),
    PlayChatAck(play::serverbound::ChatAck),
    PlayChatSessionUpdate(play::serverbound::ChatSessionUpdate),
    PlayChangeDifficulty(play::serverbound::ChangeDifficulty),
    PlayLockDifficulty(play::serverbound::LockDifficulty),
    PlayBlockEntityTagQuery(play::serverbound::BlockEntityTagQuery),
    PlayEntityTagQuery(play::serverbound::EntityTagQuery),
    PlaySpectatorAction(play::serverbound::SpectatorAction),
    PlayBundleItemSelected(play::serverbound::BundleItemSelected),
    PlaySetCarriedItem(play::serverbound::SetCarriedItem),
    PlaySetCreativeModeSlot(play::serverbound::SetCreativeModeSlot),
    PlayChatCommand(play::serverbound::ChatCommand),
    PlayCommandSuggestion(play::serverbound::CommandSuggestion),
    PlayChatCommandSigned(play::serverbound::ChatCommandSigned),
    PlayAttack(play::serverbound::Attack),
    PlayInteract(play::serverbound::Interact),
    PlayClientCommand(play::serverbound::ClientCommand),
    PlayRecipeBookSeenRecipe(play::serverbound::RecipeBookSeenRecipe),
    PlayPlaceRecipe(play::serverbound::PlaceRecipe),
    PlayRecipeBookChangeSettings(play::serverbound::RecipeBookChangeSettings),
    PlaySeenAdvancements(play::serverbound::SeenAdvancements),
    PlayContainerClick(play::serverbound::ContainerClick),
    PlayContainerClose(play::serverbound::ContainerClose),
    PlayContainerSlotStateChanged(play::serverbound::ContainerSlotStateChanged),
    PlayContainerButtonClick(play::serverbound::ContainerButtonClick),
    PlayRenameItem(play::serverbound::RenameItem),
    PlaySelectTrade(play::serverbound::SelectTrade),
    PlayEditBook(play::serverbound::EditBook),
    PlaySetBeacon(play::serverbound::SetBeacon),
    PlaySignUpdate(play::serverbound::SignUpdate),
    PlaySetCommandBlock(play::serverbound::SetCommandBlock),
    PlaySetCommandMinecart(play::serverbound::SetCommandMinecart),
    PlayPlayerCommand(play::serverbound::PlayerCommand),
    PlayPlayerInput(play::serverbound::PlayerInput),
    PlayCustomClickAction(play::serverbound::CustomClickAction),
    PlayPlayerAbilities(play::serverbound::PlayerAbilities),
    PlayUseItem(play::serverbound::UseItem),
    PlaySetStructureBlock(play::serverbound::SetStructureBlock),
    PlaySetJigsawBlock(play::serverbound::SetJigsawBlock),
    PlayJigsawGenerate(play::serverbound::JigsawGenerate),
    PlayMoveVehicle(play::serverbound::MoveVehicle),
    PlayPaddleBoat(play::serverbound::PaddleBoat),
    PlayResourcePackResponse(play::serverbound::ResourcePackResponse),

    /// A packet this crate does not model (or an unexpected ID for the state).
    Unknown {
        state: State,
        id: i32,
    },
}

/// Decode a serverbound packet. A known ID with a malformed body is an error (the connection
/// should be closed); an unknown ID is `Ok(Unknown)` and can simply be ignored.
pub fn decode_serverbound(
    state: State,
    id: i32,
    body: &[u8],
) -> Result<ServerboundPacket, DecodeError> {
    use ServerboundPacket as P;
    macro_rules! dec {
        ($variant:ident, $ty:ty) => {
            P::$variant(<$ty>::from_body(body)?)
        };
    }
    Ok(match state {
        State::Handshake => match id {
            ids::handshake::serverbound::INTENTION => dec!(Intention, handshake::Intention),
            _ => P::Unknown { state, id },
        },
        State::Status => match id {
            ids::status::serverbound::STATUS_REQUEST => dec!(StatusRequest, status::StatusRequest),
            ids::status::serverbound::PING_REQUEST => dec!(PingRequest, status::PingRequest),
            _ => P::Unknown { state, id },
        },
        State::Login => match id {
            ids::login::serverbound::HELLO => dec!(LoginHello, login::LoginHello),
            ids::login::serverbound::KEY => {
                dec!(LoginEncryptionResponse, login::EncryptionResponse)
            }
            ids::login::serverbound::CUSTOM_QUERY_ANSWER => {
                dec!(LoginCustomQueryAnswer, login::LoginCustomQueryAnswer)
            }
            ids::login::serverbound::LOGIN_ACKNOWLEDGED => {
                dec!(LoginAcknowledged, login::LoginAcknowledged)
            }
            ids::login::serverbound::COOKIE_RESPONSE => {
                dec!(LoginCookieResponse, login::CookieResponse)
            }
            _ => P::Unknown { state, id },
        },
        State::Configuration => {
            use configuration::serverbound as c;
            match id {
                ids::configuration::serverbound::CLIENT_INFORMATION => {
                    dec!(ConfigClientInformation, c::ClientInformationPacket)
                }
                ids::configuration::serverbound::CUSTOM_PAYLOAD => {
                    dec!(ConfigCustomPayload, c::CustomPayload)
                }
                ids::configuration::serverbound::COOKIE_RESPONSE => {
                    dec!(ConfigCookieResponse, c::CookieResponse)
                }
                ids::configuration::serverbound::SELECT_KNOWN_PACKS => {
                    dec!(ConfigSelectKnownPacks, c::SelectKnownPacks)
                }
                ids::configuration::serverbound::FINISH_CONFIGURATION => {
                    dec!(ConfigFinishConfiguration, c::FinishConfiguration)
                }
                ids::configuration::serverbound::KEEP_ALIVE => dec!(ConfigKeepAlive, c::KeepAlive),
                ids::configuration::serverbound::PONG => dec!(ConfigPong, c::Pong),
                ids::configuration::serverbound::RESOURCE_PACK => {
                    dec!(ConfigResourcePack, c::ResourcePackResponse)
                }
                ids::configuration::serverbound::CUSTOM_CLICK_ACTION => {
                    dec!(ConfigCustomClickAction, c::CustomClickAction)
                }
                ids::configuration::serverbound::ACCEPT_CODE_OF_CONDUCT => {
                    dec!(ConfigAcceptCodeOfConduct, c::AcceptCodeOfConduct)
                }
                _ => P::Unknown { state, id },
            }
        }
        State::Play => {
            use play::serverbound as s;
            match id {
                ids::play::serverbound::ACCEPT_TELEPORTATION => {
                    dec!(PlayAcceptTeleportation, s::AcceptTeleportation)
                }
                ids::play::serverbound::MOVE_PLAYER_POS => {
                    dec!(PlayMovePlayerPos, s::MovePlayerPos)
                }
                ids::play::serverbound::MOVE_PLAYER_POS_ROT => {
                    dec!(PlayMovePlayerPosRot, s::MovePlayerPosRot)
                }
                ids::play::serverbound::MOVE_PLAYER_ROT => {
                    dec!(PlayMovePlayerRot, s::MovePlayerRot)
                }
                ids::play::serverbound::MOVE_PLAYER_STATUS_ONLY => {
                    dec!(PlayMovePlayerStatusOnly, s::MovePlayerStatusOnly)
                }
                ids::play::serverbound::KEEP_ALIVE => dec!(PlayKeepAlive, s::KeepAlive),
                ids::play::serverbound::CONFIGURATION_ACKNOWLEDGED => {
                    dec!(PlayConfigurationAcknowledged, s::ConfigurationAcknowledged)
                }
                ids::play::serverbound::PING_REQUEST => dec!(PlayPingRequest, s::PingRequest),
                ids::play::serverbound::PONG => dec!(PlayPong, s::Pong),
                ids::play::serverbound::SET_GAME_RULE => dec!(PlaySetGameRule, s::SetGameRule),
                ids::play::serverbound::CHAT => dec!(PlayChat, s::Chat),
                ids::play::serverbound::CLIENT_TICK_END => {
                    dec!(PlayClientTickEnd, s::ClientTickEnd)
                }
                ids::play::serverbound::PLAYER_LOADED => dec!(PlayPlayerLoaded, s::PlayerLoaded),
                ids::play::serverbound::PUNCH => dec!(PlayPunch, s::Punch),
                ids::play::serverbound::CHUNK_BATCH_RECEIVED => {
                    dec!(PlayChunkBatchReceived, s::ChunkBatchReceived)
                }
                ids::play::serverbound::CLIENT_INFORMATION => {
                    dec!(PlayClientInformation, s::ClientInformationPacket)
                }
                ids::play::serverbound::CUSTOM_PAYLOAD => dec!(PlayCustomPayload, s::CustomPayload),
                ids::play::serverbound::COOKIE_RESPONSE => {
                    dec!(PlayCookieResponse, s::CookieResponse)
                }
                ids::play::serverbound::PLAYER_ACTION => dec!(PlayPlayerAction, s::PlayerAction),
                ids::play::serverbound::USE_ITEM_ON => dec!(PlayUseItemOn, s::UseItemOn),
                ids::play::serverbound::CHANGE_GAME_MODE => {
                    dec!(PlayChangeGameMode, s::ChangeGameMode)
                }
                ids::play::serverbound::TELEPORT_TO_ENTITY => {
                    dec!(PlayTeleportToEntity, s::TeleportToEntity)
                }
                ids::play::serverbound::PICK_ITEM_FROM_ENTITY => {
                    dec!(PlayPickItemFromEntity, s::PickItemFromEntity)
                }
                ids::play::serverbound::PICK_ITEM_FROM_BLOCK => {
                    dec!(PlayPickItemFromBlock, s::PickItemFromBlock)
                }
                ids::play::serverbound::SET_CARRIED_ITEM => {
                    dec!(PlaySetCarriedItem, s::SetCarriedItem)
                }
                ids::play::serverbound::SET_CREATIVE_MODE_SLOT => {
                    dec!(PlaySetCreativeModeSlot, s::SetCreativeModeSlot)
                }
                ids::play::serverbound::CHAT_COMMAND => dec!(PlayChatCommand, s::ChatCommand),
                ids::play::serverbound::COMMAND_SUGGESTION => {
                    dec!(PlayCommandSuggestion, s::CommandSuggestion)
                }
                ids::play::serverbound::CHAT_COMMAND_SIGNED => {
                    dec!(PlayChatCommandSigned, s::ChatCommandSigned)
                }
                ids::play::serverbound::ATTACK => dec!(PlayAttack, s::Attack),
                ids::play::serverbound::INTERACT => dec!(PlayInteract, s::Interact),
                ids::play::serverbound::CLIENT_COMMAND => dec!(PlayClientCommand, s::ClientCommand),
                ids::play::serverbound::RECIPE_BOOK_SEEN_RECIPE => {
                    dec!(PlayRecipeBookSeenRecipe, s::RecipeBookSeenRecipe)
                }
                ids::play::serverbound::PLACE_RECIPE => dec!(PlayPlaceRecipe, s::PlaceRecipe),
                ids::play::serverbound::RECIPE_BOOK_CHANGE_SETTINGS => {
                    dec!(PlayRecipeBookChangeSettings, s::RecipeBookChangeSettings)
                }
                ids::play::serverbound::SEEN_ADVANCEMENTS => {
                    dec!(PlaySeenAdvancements, s::SeenAdvancements)
                }
                ids::play::serverbound::CONTAINER_CLICK => {
                    dec!(PlayContainerClick, s::ContainerClick)
                }
                ids::play::serverbound::CONTAINER_CLOSE => {
                    dec!(PlayContainerClose, s::ContainerClose)
                }
                ids::play::serverbound::CONTAINER_SLOT_STATE_CHANGED => {
                    dec!(PlayContainerSlotStateChanged, s::ContainerSlotStateChanged)
                }
                ids::play::serverbound::CONTAINER_BUTTON_CLICK => {
                    dec!(PlayContainerButtonClick, s::ContainerButtonClick)
                }
                ids::play::serverbound::RENAME_ITEM => dec!(PlayRenameItem, s::RenameItem),
                ids::play::serverbound::EDIT_BOOK => dec!(PlayEditBook, s::EditBook),
                ids::play::serverbound::SET_BEACON => dec!(PlaySetBeacon, s::SetBeacon),
                ids::play::serverbound::SELECT_TRADE => dec!(PlaySelectTrade, s::SelectTrade),
                ids::play::serverbound::SIGN_UPDATE => dec!(PlaySignUpdate, s::SignUpdate),
                ids::play::serverbound::CHAT_ACK => dec!(PlayChatAck, s::ChatAck),
                ids::play::serverbound::CHAT_SESSION_UPDATE => {
                    dec!(PlayChatSessionUpdate, s::ChatSessionUpdate)
                }
                ids::play::serverbound::CHANGE_DIFFICULTY => {
                    dec!(PlayChangeDifficulty, s::ChangeDifficulty)
                }
                ids::play::serverbound::LOCK_DIFFICULTY => {
                    dec!(PlayLockDifficulty, s::LockDifficulty)
                }
                ids::play::serverbound::BLOCK_ENTITY_TAG_QUERY => {
                    dec!(PlayBlockEntityTagQuery, s::BlockEntityTagQuery)
                }
                ids::play::serverbound::ENTITY_TAG_QUERY => {
                    dec!(PlayEntityTagQuery, s::EntityTagQuery)
                }
                ids::play::serverbound::SPECTATOR_ACTION => {
                    dec!(PlaySpectatorAction, s::SpectatorAction)
                }
                ids::play::serverbound::BUNDLE_ITEM_SELECTED => {
                    dec!(PlayBundleItemSelected, s::BundleItemSelected)
                }
                ids::play::serverbound::SET_COMMAND_BLOCK => {
                    dec!(PlaySetCommandBlock, s::SetCommandBlock)
                }
                ids::play::serverbound::SET_COMMAND_MINECART => {
                    dec!(PlaySetCommandMinecart, s::SetCommandMinecart)
                }
                ids::play::serverbound::PLAYER_COMMAND => dec!(PlayPlayerCommand, s::PlayerCommand),
                ids::play::serverbound::PLAYER_INPUT => dec!(PlayPlayerInput, s::PlayerInput),
                ids::play::serverbound::CUSTOM_CLICK_ACTION => {
                    dec!(PlayCustomClickAction, s::CustomClickAction)
                }
                ids::play::serverbound::PLAYER_ABILITIES => {
                    dec!(PlayPlayerAbilities, s::PlayerAbilities)
                }
                ids::play::serverbound::USE_ITEM => dec!(PlayUseItem, s::UseItem),
                ids::play::serverbound::SET_STRUCTURE_BLOCK => {
                    dec!(PlaySetStructureBlock, s::SetStructureBlock)
                }
                ids::play::serverbound::SET_JIGSAW_BLOCK => {
                    dec!(PlaySetJigsawBlock, s::SetJigsawBlock)
                }
                ids::play::serverbound::JIGSAW_GENERATE => {
                    dec!(PlayJigsawGenerate, s::JigsawGenerate)
                }
                ids::play::serverbound::MOVE_VEHICLE => dec!(PlayMoveVehicle, s::MoveVehicle),
                ids::play::serverbound::PADDLE_BOAT => dec!(PlayPaddleBoat, s::PaddleBoat),
                ids::play::serverbound::RESOURCE_PACK => {
                    dec!(PlayResourcePackResponse, s::ResourcePackResponse)
                }
                _ => P::Unknown { state, id },
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Encode;

    #[test]
    fn dispatch_known_and_unknown() {
        let body = play::serverbound::KeepAlive { id: 7 }
            .encode_to_vec()
            .unwrap();
        assert_eq!(
            decode_serverbound(State::Play, ids::play::serverbound::KEEP_ALIVE, &body).unwrap(),
            ServerboundPacket::PlayKeepAlive(play::serverbound::KeepAlive { id: 7 })
        );
        // same body in configuration state is a different id
        assert_eq!(
            decode_serverbound(
                State::Configuration,
                ids::configuration::serverbound::KEEP_ALIVE,
                &body
            )
            .unwrap(),
            ServerboundPacket::ConfigKeepAlive(configuration::serverbound::KeepAlive { id: 7 })
        );
        // Unknown IDs are skippable; known malformed packets are rejected.
        assert_eq!(
            decode_serverbound(State::Play, 999, &[1, 2, 3]).unwrap(),
            ServerboundPacket::Unknown { state: State::Play, id: 999 }
        );
        assert!(decode_serverbound(State::Play, ids::play::serverbound::PING_REQUEST, &[1, 2, 3]).is_err());
        // the chat, difficulty and query requests are typed
        assert_eq!(
            decode_serverbound(State::Play, ids::play::serverbound::CHAT_ACK, &[3]).unwrap(),
            ServerboundPacket::PlayChatAck(play::serverbound::ChatAck { offset: 3 })
        );
        assert_eq!(
            decode_serverbound(State::Play, ids::play::serverbound::LOCK_DIFFICULTY, &[1]).unwrap(),
            ServerboundPacket::PlayLockDifficulty(play::serverbound::LockDifficulty {
                locked: true
            })
        );
        // known id, malformed body
        assert!(decode_serverbound(State::Play, ids::play::serverbound::KEEP_ALIVE, &[1]).is_err());
        assert!(
            decode_serverbound(State::Play, ids::play::serverbound::KEEP_ALIVE, &[0; 9]).is_err()
        );
    }

    #[test]
    fn dispatch_never_panics_on_garbage() {
        for state in [
            State::Handshake,
            State::Status,
            State::Login,
            State::Configuration,
            State::Play,
        ] {
            for id in 0..80 {
                for len in 0..40usize {
                    let body: Vec<u8> = (0..len)
                        .map(|i| (i as u8).wrapping_mul(37).wrapping_add(id as u8))
                        .collect();
                    let _ = decode_serverbound(state, id, &body);
                    let _ = decode_serverbound(state, id, &vec![0xFF; len]);
                }
            }
        }
    }

    #[test]
    fn dispatch_ids_match_types() {
        use configuration::serverbound as c;
        use play::serverbound as s;
        assert_eq!(s::AcceptTeleportation::ID, 0);
        assert_eq!(s::Chat::ID, 9);
        assert_eq!(s::ChunkBatchReceived::ID, 11);
        assert_eq!(s::ClientTickEnd::ID, 13);
        assert_eq!(s::ClientInformationPacket::ID, 14);
        assert_eq!(s::CustomPayload::ID, 22);
        assert_eq!(s::KeepAlive::ID, 28);
        assert_eq!(s::MovePlayerPos::ID, 30);
        assert_eq!(s::MovePlayerPosRot::ID, 31);
        assert_eq!(s::MovePlayerRot::ID, 32);
        assert_eq!(s::MovePlayerStatusOnly::ID, 33);
        assert_eq!(s::PlayerLoaded::ID, 44);
        assert_eq!(s::Punch::ID, 46);
        assert_eq!(s::ChatCommand::ID, 7);
        assert_eq!(s::ChatCommandSigned::ID, 8);
        assert_eq!(s::PlayerAction::ID, 41);
        assert_eq!(s::ResourcePackResponse::ID, 50);
        assert_eq!(s::SetCarriedItem::ID, 54);
        assert_eq!(s::SetCreativeModeSlot::ID, 57);
        assert_eq!(s::UseItemOn::ID, 66);
        assert_eq!(c::ClientInformationPacket::ID, 0);
        assert_eq!(c::ResourcePackResponse::ID, 6);
        assert_eq!(c::AcceptCodeOfConduct::ID, 9);
    }
}
