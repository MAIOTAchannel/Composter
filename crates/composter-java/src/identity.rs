//! Player identity rules of offline mode.

use md5::{Digest, Md5};
use uuid::Uuid;

/// `StringUtil.isValidPlayerName`: at most 16 UTF-16 units, all printable ASCII without space.
/// An empty name is rejected as well.
pub fn is_valid_player_name(name: &str) -> bool {
    !name.is_empty()
        && name.encode_utf16().count() <= 16
        && name.chars().all(|c| c > ' ' && (c as u32) < 127)
}

/// `UUIDUtil.createOfflinePlayerUUID`: `UUID.nameUUIDFromBytes("OfflinePlayer:" + name)`,
/// i.e. an MD5 based (version 3) UUID.
pub fn offline_uuid(name: &str) -> Uuid {
    name_uuid_from_bytes(format!("OfflinePlayer:{name}").as_bytes())
}

/// `UUID.nameUUIDFromBytes`: the MD5 based (version 3) UUID of `data`.
pub fn name_uuid_from_bytes(data: &[u8]) -> Uuid {
    let digest = Md5::digest(data);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest);
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_valid_player_name("Steve"));
        assert!(is_valid_player_name("a_b-C.9~"));
        assert!(is_valid_player_name("1234567890123456"));
        assert!(!is_valid_player_name("12345678901234567"));
        assert!(!is_valid_player_name(""));
        assert!(!is_valid_player_name("has space"));
        assert!(!is_valid_player_name("tab\t"));
        assert!(!is_valid_player_name("caf\u{e9}"));
        assert!(!is_valid_player_name("del\u{7f}"));
    }

    #[test]
    fn offline_uuid_matches_java() {
        // Well known offline-mode UUID of "Notch".
        assert_eq!(
            offline_uuid("Notch").to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
        let u = offline_uuid("Steve");
        assert_eq!(u.get_version_num(), 3);
        assert_eq!(u, offline_uuid("Steve"));
        assert_ne!(u, offline_uuid("steve"));
    }
}
