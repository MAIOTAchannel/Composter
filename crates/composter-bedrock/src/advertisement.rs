//! The unconnected pong payload shown in the in-game server list.
//!
//! Format as written by gophertunnel (`minecraft/listener.go`, `updatePongData`):
//! `MCPE;<motd>;<protocol>;<version>;<players>;<max>;<guid>;<sub motd>;<game mode>;1;<port v4>;<port v6>;0;0;`
//! The field after the game mode is a flag that clients only accept as exactly `1` when the pong
//! has ten or more fields.

use bytes::Bytes;
use composter_bedrock_protocol::ProtocolVersion;
use composter_core::session::GameMode;

/// Server names are cut to this many characters so the payload stays far below the
/// RakNet limit of 600 bytes.
pub const MAX_MOTD_CHARS: usize = 100;
/// Second line of the server list entry.
const SUB_MOTD: &str = "mcs";

/// Everything that goes into the advertisement.
#[derive(Debug, Clone)]
pub struct Advertisement<'a> {
    pub motd: &'a str,
    pub players: u32,
    pub max_players: u32,
    pub guid: i64,
    pub game_mode: GameMode,
    pub port: u16,
}

fn game_mode_name(mode: GameMode) -> &'static str {
    match mode {
        GameMode::Survival => "Survival",
        GameMode::Creative => "Creative",
        GameMode::Adventure => "Adventure",
        GameMode::Spectator => "Spectator",
    }
}

/// `;` separates fields and line breaks are not shown, so both are dropped from the name.
fn clean_motd(motd: &str) -> String {
    motd.chars()
        .filter(|c| *c != ';' && !c.is_control())
        .take(MAX_MOTD_CHARS)
        .collect()
}

impl Advertisement<'_> {
    /// The payload for the newest supported protocol: clients of older supported versions
    /// still connect (the server list only shows a version label).
    pub fn encode(&self) -> Bytes {
        let newest = ProtocolVersion::newest();
        let motd = clean_motd(self.motd);
        Bytes::from(format!(
            "MCPE;{};{};{};{};{};{};{};{};1;{};{};0;0;",
            motd,
            newest.number(),
            newest.game_version(),
            self.players,
            self.max_players,
            self.guid,
            SUB_MOTD,
            game_mode_name(self.game_mode),
            self.port,
            self.port,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_format() {
        let ad = Advertisement {
            motd: "My; Server\n",
            players: 3,
            max_players: 20,
            guid: -1234,
            game_mode: GameMode::Creative,
            port: 19132,
        };
        assert_eq!(
            &ad.encode()[..],
            b"MCPE;My Server;2259;1.26.70;3;20;-1234;mcs;Creative;1;19132;19132;0;0;"
        );
    }

    #[test]
    fn long_motd_is_cut() {
        let long = "x".repeat(1000);
        let ad = Advertisement {
            motd: &long,
            players: 0,
            max_players: 1,
            guid: 1,
            game_mode: GameMode::Survival,
            port: 1,
        };
        let bytes = ad.encode();
        assert!(bytes.len() < composter_raknet::limits::MAX_ADVERTISEMENT_LEN);
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert_eq!(text.split(';').nth(1).unwrap().len(), MAX_MOTD_CHARS);
        assert_eq!(
            text.split(';').count(),
            15,
            "13 fields plus the trailing empty one"
        );
    }
}
