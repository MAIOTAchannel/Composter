//! Configuration state.
//!
//! Vanilla order (server side): `custom_payload` (brand), `update_enabled_features`,
//! `select_known_packs`; after the client's `select_known_packs` reply: one `registry_data`
//! per synchronized registry, then `update_tags`, then `finish_configuration`.

use crate::codec::*;

/// A configuration packet whose body is the same as the play packet `$inner`
/// (vanilla shares these between the two states through the common protocol).
macro_rules! shared_body {
    ($(#[$m:meta])* $name:ident, $inner:ty) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name(pub $inner);
        impl Encode for $name {
            fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
                self.0.encode(out)
            }
        }
        impl Decode for $name {
            fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
                Ok($name(<$inner as Decode>::decode(r)?))
            }
        }
    };
}

pub mod clientbound {
    use super::*;
    use crate::packets::KnownPack;

    /// One registry entry. `data == None` means "the client already has this entry in a known
    /// pack" (we negotiate `minecraft:core`, so all vanilla entries are sent without data).
    #[derive(Debug, Clone, PartialEq)]
    pub struct RegistryEntry {
        pub id: Identifier,
        pub data: Option<composter_nbt::Tag>,
    }

    /// `registry_data`: the entry order defines the network ids of this registry.
    #[derive(Debug, Clone, PartialEq)]
    pub struct RegistryData {
        pub registry: Identifier,
        pub entries: Vec<RegistryEntry>,
    }

    impl Encode for RegistryData {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.registry.encode(out)?;
            out.put_count(self.entries.len(), i32::MAX as usize)?;
            for e in &self.entries {
                e.id.encode(out)?;
                match &e.data {
                    Some(tag) => {
                        out.put_bool(true);
                        out.put_nbt(tag)?;
                    }
                    None => out.put_bool(false),
                }
            }
            Ok(())
        }
    }
    impl Decode for RegistryData {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let registry = Identifier::decode(r)?;
            let entries = r.list(i32::MAX as usize, |r| {
                Ok(RegistryEntry {
                    id: Identifier::decode(r)?,
                    data: r.optional(|r| r.nbt())?,
                })
            })?;
            Ok(RegistryData { registry, entries })
        }
    }
    packet!(
        RegistryData,
        Configuration,
        Clientbound,
        configuration::clientbound::REGISTRY_DATA
    );

    /// Members of one tag as numeric ids.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct TagList {
        pub name: Identifier,
        pub ids: Vec<i32>,
    }

    /// All tags of one registry.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RegistryTags {
        pub registry: Identifier,
        pub tags: Vec<TagList>,
    }

    /// `update_tags` (shared "common" packet; also valid in play with another id).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct UpdateTags {
        pub registries: Vec<RegistryTags>,
    }
    impl Encode for UpdateTags {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.registries.len(), i32::MAX as usize)?;
            for reg in &self.registries {
                reg.registry.encode(out)?;
                out.put_count(reg.tags.len(), i32::MAX as usize)?;
                for tag in &reg.tags {
                    tag.name.encode(out)?;
                    out.put_count(tag.ids.len(), i32::MAX as usize)?;
                    for id in &tag.ids {
                        out.put_varint(*id);
                    }
                }
            }
            Ok(())
        }
    }
    impl Decode for UpdateTags {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let registries = r.list(i32::MAX as usize, |r| {
                let registry = Identifier::decode(r)?;
                let tags = r.list(i32::MAX as usize, |r| {
                    let name = Identifier::decode(r)?;
                    let ids = r.list(i32::MAX as usize, |r| r.varint())?;
                    Ok(TagList { name, ids })
                })?;
                Ok(RegistryTags { registry, tags })
            })?;
            Ok(UpdateTags { registries })
        }
    }
    packet!(
        UpdateTags,
        Configuration,
        Clientbound,
        configuration::clientbound::UPDATE_TAGS
    );

    /// `select_known_packs`: packs the server offers.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SelectKnownPacks {
        pub packs: Vec<KnownPack>,
    }
    impl Encode for SelectKnownPacks {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.packs.len(), i32::MAX as usize)?;
            self.packs.iter().try_for_each(|p| p.encode(out))
        }
    }
    impl Decode for SelectKnownPacks {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SelectKnownPacks {
                packs: r.list(i32::MAX as usize, KnownPack::decode)?,
            })
        }
    }
    packet!(
        SelectKnownPacks,
        Configuration,
        Clientbound,
        configuration::clientbound::SELECT_KNOWN_PACKS
    );

    /// `update_enabled_features`: e.g. `minecraft:vanilla`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct UpdateEnabledFeatures {
        pub features: Vec<Identifier>,
    }
    impl UpdateEnabledFeatures {
        pub fn vanilla() -> Self {
            UpdateEnabledFeatures {
                features: vec![Identifier::minecraft("vanilla")],
            }
        }
    }
    impl Encode for UpdateEnabledFeatures {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.features.len(), i32::MAX as usize)?;
            self.features.iter().try_for_each(|f| f.encode(out))
        }
    }
    impl Decode for UpdateEnabledFeatures {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(UpdateEnabledFeatures {
                features: r.list(i32::MAX as usize, Identifier::decode)?,
            })
        }
    }
    packet!(
        UpdateEnabledFeatures,
        Configuration,
        Clientbound,
        configuration::clientbound::UPDATE_ENABLED_FEATURES
    );

    cookie_request!();
    packet!(CookieRequest, Configuration, Clientbound, configuration::clientbound::COOKIE_REQUEST);

    store_cookie!();
    packet!(StoreCookie, Configuration, Clientbound, configuration::clientbound::STORE_COOKIE);

    custom_payload!(1_048_576);
    packet!(
        CustomPayload,
        Configuration,
        Clientbound,
        configuration::clientbound::CUSTOM_PAYLOAD
    );

    unit_packet!(
        /// `finish_configuration`: the client answers with its own and switches to play.
        FinishConfiguration
    );
    packet!(
        FinishConfiguration,
        Configuration,
        Clientbound,
        configuration::clientbound::FINISH_CONFIGURATION
    );

    keep_alive!();
    packet!(
        KeepAlive,
        Configuration,
        Clientbound,
        configuration::clientbound::KEEP_ALIVE
    );

    disconnect!();
    packet!(
        Disconnect,
        Configuration,
        Clientbound,
        configuration::clientbound::DISCONNECT
    );

    shared_body!(
        /// `transfer`: the client reconnects to another server.
        Transfer,
        crate::packets::play::clientbound::Transfer
    );
    packet!(Transfer, Configuration, Clientbound, configuration::clientbound::TRANSFER);

    shared_body!(
        /// `server_links`: the links of the pause screen.
        ServerLinks,
        crate::packets::play::clientbound::ServerLinks
    );
    packet!(ServerLinks, Configuration, Clientbound, configuration::clientbound::SERVER_LINKS);

    shared_body!(
        /// `resource_pack_push`: asks the client to load a resource pack before joining.
        ResourcePackPush,
        crate::packets::play::clientbound::ResourcePackPush
    );
    packet!(
        ResourcePackPush,
        Configuration,
        Clientbound,
        configuration::clientbound::RESOURCE_PACK_PUSH
    );

    shared_body!(
        /// `post_effects`: the post-processing effects the client applies.
        PostEffects,
        crate::packets::play::clientbound::PostEffects
    );
    packet!(PostEffects, Configuration, Clientbound, configuration::clientbound::POST_EFFECTS);

    shared_body!(
        /// `show_dialog`: opens a dialog screen.
        ShowDialog,
        crate::packets::play::clientbound::ShowDialog
    );
    packet!(ShowDialog, Configuration, Clientbound, configuration::clientbound::SHOW_DIALOG);

    unit_packet!(
        /// `clear_dialog`: closes the dialog screen.
        ClearDialog
    );
    packet!(ClearDialog, Configuration, Clientbound, configuration::clientbound::CLEAR_DIALOG);

    unit_packet!(
        /// `reset_chat`: the client forgets its chat state (signed chat session, history).
        ResetChat
    );
    packet!(ResetChat, Configuration, Clientbound, configuration::clientbound::RESET_CHAT);

    shared_body!(
        /// `resource_pack_pop`: removes one pushed pack, or all of them without an id.
        ResourcePackPop,
        crate::packets::play::clientbound::ResourcePackPop
    );
    packet!(
        ResourcePackPop,
        Configuration,
        Clientbound,
        configuration::clientbound::RESOURCE_PACK_POP
    );

    shared_body!(
        /// `custom_report_details`: extra lines for the client's crash reports.
        CustomReportDetails,
        crate::packets::play::clientbound::CustomReportDetails
    );
    packet!(
        CustomReportDetails,
        Configuration,
        Clientbound,
        configuration::clientbound::CUSTOM_REPORT_DETAILS
    );

    shared_body!(
        /// `ping`: the client answers with a `pong` carrying the same id.
        Ping,
        crate::packets::play::clientbound::Ping
    );
    packet!(Ping, Configuration, Clientbound, configuration::clientbound::PING);

    /// `code_of_conduct`: the text the player has to accept before joining.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CodeOfConduct {
        pub text: String,
    }
    impl Encode for CodeOfConduct {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.text, MAX_STRING)
        }
    }
    impl Decode for CodeOfConduct {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(CodeOfConduct {
                text: r.string(MAX_STRING)?,
            })
        }
    }
    packet!(
        CodeOfConduct,
        Configuration,
        Clientbound,
        configuration::clientbound::CODE_OF_CONDUCT
    );
}

pub mod serverbound {
    use super::*;
    use crate::packets::{ClientInformation, KnownPack};

    /// `client_information` in the configuration state.
    #[derive(Debug, Clone, PartialEq)]
    pub struct ClientInformationPacket(pub ClientInformation);
    impl Encode for ClientInformationPacket {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.0.encode(out)
        }
    }
    impl Decode for ClientInformationPacket {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ClientInformationPacket(ClientInformation::decode(r)?))
        }
    }
    packet!(
        ClientInformationPacket,
        Configuration,
        Serverbound,
        configuration::serverbound::CLIENT_INFORMATION
    );

    cookie_response!();
    packet!(CookieResponse, Configuration, Serverbound, configuration::serverbound::COOKIE_RESPONSE);

    custom_payload!(32767);
    packet!(
        CustomPayload,
        Configuration,
        Serverbound,
        configuration::serverbound::CUSTOM_PAYLOAD
    );

    /// `select_known_packs`: the packs the client has among those offered.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SelectKnownPacks {
        pub packs: Vec<KnownPack>,
    }
    impl SelectKnownPacks {
        /// True if the client reported exactly the vanilla core pack (then registry entries may
        /// be sent without data).
        pub fn has_vanilla_core(&self) -> bool {
            self.packs == [KnownPack::vanilla_core()]
        }
    }
    impl Encode for SelectKnownPacks {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.packs.len(), 64)?;
            self.packs.iter().try_for_each(|p| p.encode(out))
        }
    }
    impl Decode for SelectKnownPacks {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SelectKnownPacks {
                packs: r.list(64, KnownPack::decode)?,
            })
        }
    }
    packet!(
        SelectKnownPacks,
        Configuration,
        Serverbound,
        configuration::serverbound::SELECT_KNOWN_PACKS
    );

    unit_packet!(
        /// `finish_configuration` (serverbound): the client is ready for play.
        FinishConfiguration
    );
    packet!(
        FinishConfiguration,
        Configuration,
        Serverbound,
        configuration::serverbound::FINISH_CONFIGURATION
    );

    keep_alive!();
    packet!(
        KeepAlive,
        Configuration,
        Serverbound,
        configuration::serverbound::KEEP_ALIVE
    );

    shared_body!(
        /// `pong`: the answer to a configuration `ping`.
        Pong,
        crate::packets::play::serverbound::Pong
    );
    packet!(Pong, Configuration, Serverbound, configuration::serverbound::PONG);

    shared_body!(
        /// `resource_pack`: how the client got on with a pushed pack.
        ResourcePackResponse,
        crate::packets::play::serverbound::ResourcePackResponse
    );
    packet!(
        ResourcePackResponse,
        Configuration,
        Serverbound,
        configuration::serverbound::RESOURCE_PACK
    );

    shared_body!(
        /// `custom_click_action`: a dialog button reporting its identifier and payload.
        CustomClickAction,
        crate::packets::play::serverbound::CustomClickAction
    );
    packet!(
        CustomClickAction,
        Configuration,
        Serverbound,
        configuration::serverbound::CUSTOM_CLICK_ACTION
    );

    unit_packet!(
        /// `accept_code_of_conduct`: the player accepted the code of conduct.
        AcceptCodeOfConduct
    );
    packet!(
        AcceptCodeOfConduct,
        Configuration,
        Serverbound,
        configuration::serverbound::ACCEPT_CODE_OF_CONDUCT
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::{ClientInformation, KnownPack, Packet};
    use composter_nbt::Tag;

    #[test]
    fn registry_data_roundtrip() {
        let p = clientbound::RegistryData {
            registry: Identifier::minecraft("worldgen/biome"),
            entries: vec![
                clientbound::RegistryEntry {
                    id: Identifier::minecraft("plains"),
                    data: None,
                },
                clientbound::RegistryEntry {
                    id: Identifier::minecraft("custom"),
                    data: Some(Tag::Compound(Tag::compound().with("x", 1i32))),
                },
            ],
        };
        let body = p.to_body().unwrap();
        assert_eq!(clientbound::RegistryData::from_body(&body).unwrap(), p);
        assert_eq!(clientbound::RegistryData::ID, 7);
    }

    #[test]
    fn update_tags_roundtrip() {
        let p = clientbound::UpdateTags {
            registries: vec![clientbound::RegistryTags {
                registry: Identifier::minecraft("block"),
                tags: vec![clientbound::TagList {
                    name: Identifier::minecraft("logs"),
                    ids: vec![0, 5, 300, 70000],
                }],
            }],
        };
        assert_eq!(
            clientbound::UpdateTags::from_body(&p.to_body().unwrap()).unwrap(),
            p
        );
        assert_eq!(clientbound::UpdateTags::ID, 14);
    }

    #[test]
    fn known_packs() {
        let p = clientbound::SelectKnownPacks {
            packs: vec![KnownPack::vanilla_core()],
        };
        assert_eq!(
            clientbound::SelectKnownPacks::from_body(&p.to_body().unwrap()).unwrap(),
            p
        );
        let reply = serverbound::SelectKnownPacks {
            packs: vec![KnownPack::vanilla_core()],
        };
        let body = reply.to_body().unwrap();
        let back = serverbound::SelectKnownPacks::from_body(&body).unwrap();
        assert!(back.has_vanilla_core());
        assert!(!serverbound::SelectKnownPacks { packs: vec![] }.has_vanilla_core());
        // wire check: 1 pack, "minecraft", "core", "26.3"
        assert_eq!(&body[..6], [1, 9, b'm', b'i', b'n', b'e']);
        // more than 64 packs is rejected on decode
        let mut big = Vec::new();
        big.put_varint(65);
        assert!(serverbound::SelectKnownPacks::from_body(&big).is_err());
        assert_eq!(
            (
                clientbound::SelectKnownPacks::ID,
                serverbound::SelectKnownPacks::ID
            ),
            (15, 7)
        );
    }

    #[test]
    fn small_packets() {
        let p = clientbound::UpdateEnabledFeatures::vanilla();
        assert_eq!(
            clientbound::UpdateEnabledFeatures::from_body(&p.to_body().unwrap()).unwrap(),
            p
        );

        let brand = clientbound::CustomPayload::brand("mcs").unwrap();
        let back = clientbound::CustomPayload::from_body(&brand.to_body().unwrap()).unwrap();
        assert_eq!(back.as_brand().as_deref(), Some("mcs"));
        assert_eq!(
            (
                clientbound::CustomPayload::ID,
                serverbound::CustomPayload::ID
            ),
            (1, 2)
        );

        assert_eq!(
            clientbound::FinishConfiguration::from_body(&[]).unwrap(),
            clientbound::FinishConfiguration
        );
        assert_eq!(
            serverbound::FinishConfiguration::from_body(&[]).unwrap(),
            serverbound::FinishConfiguration
        );
        assert_eq!(
            (
                clientbound::FinishConfiguration::ID,
                serverbound::FinishConfiguration::ID
            ),
            (3, 3)
        );

        let k = clientbound::KeepAlive { id: 99 };
        assert_eq!(
            clientbound::KeepAlive::from_body(&k.to_body().unwrap()).unwrap(),
            k
        );
        let k = serverbound::KeepAlive { id: -1 };
        assert_eq!(
            serverbound::KeepAlive::from_body(&k.to_body().unwrap()).unwrap(),
            k
        );
        assert_eq!(
            (clientbound::KeepAlive::ID, serverbound::KeepAlive::ID),
            (4, 4)
        );

        let d = clientbound::Disconnect {
            reason: Component::text("bye"),
        };
        assert_eq!(
            clientbound::Disconnect::from_body(&d.to_body().unwrap()).unwrap(),
            d
        );
        assert_eq!(clientbound::Disconnect::ID, 2);

        let ci = serverbound::ClientInformationPacket(ClientInformation::default());
        assert_eq!(
            serverbound::ClientInformationPacket::from_body(&ci.to_body().unwrap()).unwrap(),
            ci
        );
        assert_eq!(serverbound::ClientInformationPacket::ID, 0);
    }

    #[test]
    fn custom_payload_limits() {
        let big = serverbound::CustomPayload {
            channel: Identifier::minecraft("x"),
            data: vec![0; 40000],
        };
        assert!(big.to_body().is_err());
        let mut body = Vec::new();
        Identifier::minecraft("x").encode(&mut body).unwrap();
        body.extend(std::iter::repeat_n(0u8, 40000));
        assert!(serverbound::CustomPayload::from_body(&body).is_err());
    }

    #[test]
    fn common_packets_share_play_bodies_under_configuration_ids() {
        use crate::codec::Component;
        let id = uuid::Uuid::from_u128(5);
        let ping = clientbound::Ping(crate::packets::play::clientbound::Ping { id: 4 });
        assert_eq!(
            clientbound::Ping::from_body(&ping.to_body().unwrap()).unwrap(),
            ping
        );
        let pong = serverbound::Pong(crate::packets::play::serverbound::Pong { id: 4 });
        assert_eq!(pong.to_body().unwrap(), 4i32.to_be_bytes());
        let pop = clientbound::ResourcePackPop(crate::packets::play::clientbound::ResourcePackPop {
            id: Some(id),
        });
        assert_eq!(
            clientbound::ResourcePackPop::from_body(&pop.to_body().unwrap()).unwrap(),
            pop
        );
        let response = serverbound::ResourcePackResponse(
            crate::packets::play::serverbound::ResourcePackResponse { id, action: 0 },
        );
        assert_eq!(
            serverbound::ResourcePackResponse::from_body(&response.to_body().unwrap()).unwrap(),
            response
        );
        let links = clientbound::ServerLinks(crate::packets::play::clientbound::ServerLinks {
            links: vec![crate::packets::play::clientbound::ServerLink {
                known_type: Some(1),
                label: None,
                url: "https://example.com".into(),
            }],
        });
        assert_eq!(
            clientbound::ServerLinks::from_body(&links.to_body().unwrap()).unwrap(),
            links
        );
        let dialog = clientbound::ShowDialog(crate::packets::play::clientbound::ShowDialog {
            registered: Some(2),
            inline: None,
        });
        assert_eq!(
            clientbound::ShowDialog::from_body(&dialog.to_body().unwrap()).unwrap(),
            dialog
        );
        assert_eq!(clientbound::ClearDialog::from_body(&[]).unwrap(), clientbound::ClearDialog);
        assert_eq!(clientbound::ResetChat::from_body(&[]).unwrap(), clientbound::ResetChat);
        assert_eq!(
            serverbound::AcceptCodeOfConduct::from_body(&[]).unwrap(),
            serverbound::AcceptCodeOfConduct
        );
        let conduct = clientbound::CodeOfConduct {
            text: "be kind".into(),
        };
        assert_eq!(
            clientbound::CodeOfConduct::from_body(&conduct.to_body().unwrap()).unwrap(),
            conduct
        );
        let transfer = clientbound::Transfer(crate::packets::play::clientbound::Transfer {
            host: "example.com".into(),
            port: 25566,
        });
        assert_eq!(
            clientbound::Transfer::from_body(&transfer.to_body().unwrap()).unwrap(),
            transfer
        );
        let effects = clientbound::PostEffects(crate::packets::play::clientbound::PostEffects {
            effects: vec![Identifier::minecraft("creeper")],
        });
        assert_eq!(
            clientbound::PostEffects::from_body(&effects.to_body().unwrap()).unwrap(),
            effects
        );
        let details = clientbound::CustomReportDetails(
            crate::packets::play::clientbound::CustomReportDetails {
                details: vec![("a".into(), "b".into())],
            },
        );
        assert_eq!(
            clientbound::CustomReportDetails::from_body(&details.to_body().unwrap()).unwrap(),
            details
        );
        let click = serverbound::CustomClickAction(
            crate::packets::play::serverbound::CustomClickAction {
                id: Identifier::minecraft("button"),
                payload: Some(Tag::Compound(Tag::compound().with("x", 1i32))),
            },
        );
        assert_eq!(
            serverbound::CustomClickAction::from_body(&click.to_body().unwrap()).unwrap(),
            click
        );
        let _ = Component::text("x");
        // configuration ids (clientbound, then serverbound)
        assert_eq!(
            [
                clientbound::Ping::ID,
                clientbound::ResetChat::ID,
                clientbound::ResourcePackPop::ID,
                clientbound::ResourcePackPush::ID,
                clientbound::PostEffects::ID,
                clientbound::Transfer::ID,
                clientbound::CustomReportDetails::ID,
                clientbound::ServerLinks::ID,
                clientbound::ClearDialog::ID,
                clientbound::ShowDialog::ID,
                clientbound::CodeOfConduct::ID,
            ],
            [5, 6, 8, 9, 10, 12, 16, 17, 18, 19, 20]
        );
        assert_eq!(
            [
                serverbound::Pong::ID,
                serverbound::ResourcePackResponse::ID,
                serverbound::CustomClickAction::ID,
                serverbound::AcceptCodeOfConduct::ID,
            ],
            [5, 6, 8, 9]
        );
    }
}
