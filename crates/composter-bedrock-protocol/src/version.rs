//! The supported protocol versions, in one table.
//!
//! Adding a version: append one [`VersionInfo`] row to [`SUPPORTED_VERSIONS`], add a
//! `ProtocolVersion::V....` constant, and follow the checklist in the crate docs.

use std::fmt;

/// A supported Bedrock protocol version. Ordered by protocol number, so field-level overrides
/// read naturally: `if v >= ProtocolVersion::V2259 { ... }`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolVersion(u32);

/// One row of the version table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionInfo {
    pub protocol: u32,
    pub game_version: &'static str,
}

/// Every protocol version this crate can speak, oldest first. Keep it sorted.
pub const SUPPORTED_VERSIONS: &[VersionInfo] = &[
    VersionInfo {
        protocol: 2225,
        game_version: "1.26.60",
    },
    VersionInfo {
        protocol: 2259,
        game_version: "1.26.70",
    },
];

impl ProtocolVersion {
    pub const V2225: ProtocolVersion = ProtocolVersion(2225);
    pub const V2259: ProtocolVersion = ProtocolVersion(2259);

    /// Look up a protocol number (as sent in RequestNetworkSettings/Login).
    pub fn from_number(number: u32) -> Option<ProtocolVersion> {
        SUPPORTED_VERSIONS
            .iter()
            .find(|v| v.protocol == number)
            .map(|v| ProtocolVersion(v.protocol))
    }

    pub fn is_supported(number: u32) -> bool {
        Self::from_number(number).is_some()
    }

    pub fn newest() -> ProtocolVersion {
        // The table is never empty; fall back to the constant to stay panic-free.
        SUPPORTED_VERSIONS
            .last()
            .map_or(Self::V2259, |v| ProtocolVersion(v.protocol))
    }

    pub fn oldest() -> ProtocolVersion {
        SUPPORTED_VERSIONS
            .first()
            .map_or(Self::V2225, |v| ProtocolVersion(v.protocol))
    }

    pub fn all() -> impl Iterator<Item = ProtocolVersion> {
        SUPPORTED_VERSIONS
            .iter()
            .map(|v| ProtocolVersion(v.protocol))
    }

    pub fn number(self) -> u32 {
        self.0
    }

    /// The `x.y.z` game version string, e.g. `"1.26.70"`.
    pub fn game_version(self) -> &'static str {
        SUPPORTED_VERSIONS
            .iter()
            .find(|v| v.protocol == self.0)
            .map_or("", |v| v.game_version)
    }

    /// `self >= other`; reads better than a comparison in field overrides.
    pub fn at_least(self, other: ProtocolVersion) -> bool {
        self >= other
    }
}

impl fmt::Debug for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.0, self.game_version())
    }
}

/// How to turn away a client whose protocol number is not in [`SUPPORTED_VERSIONS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginRefusal {
    /// The client is older than (or between) the supported versions: "outdated client".
    ClientOutdated,
    /// The client is newer than every supported version: "outdated server".
    ServerOutdated,
}

impl LoginRefusal {
    /// `None` when `number` is supported.
    pub fn for_protocol(number: u32) -> Option<LoginRefusal> {
        if ProtocolVersion::is_supported(number) {
            None
        } else if number > ProtocolVersion::newest().number() {
            Some(LoginRefusal::ServerOutdated)
        } else {
            Some(LoginRefusal::ClientOutdated)
        }
    }

    /// The `PlayStatus` status value to send (`LoginFailedClient` = 1, `LoginFailedServer` = 2).
    pub fn play_status(self) -> i32 {
        match self {
            LoginRefusal::ClientOutdated => 1,
            LoginRefusal::ServerOutdated => 2,
        }
    }

    /// Ready-to-send bytes for this refusal: a PlayStatus in an *uncompressed* batch. Compression
    /// is not negotiated yet at this point of the handshake, and `PlayStatus` has the same id in
    /// every version, so no version context is needed.
    pub fn response_bytes(self) -> Vec<u8> {
        let mut body = crate::codec::Writer::new();
        body.var_u32(crate::ids::PacketKind::PlayStatus.base_id());
        body.i32_be(self.play_status());
        crate::batch::encode_plain(&[body.into_inner()])
    }
}
