//! Player identity rules for Bedrock clients.
//!
//! **Offline mode** trusts nothing from the login chain: the display name is whatever the client
//! claims, the XUID/UUID in the chain are unsigned claims and are ignored, and the key material
//! is never checked. The identity is derived from the name alone, so two sessions with the same
//! name are the same player (the core refuses the second one).
//!
//! **Online mode** takes the identity from the verified Xbox Live account (see [`crate::online`]):
//!
//! * UUID: [`online_uuid`], the Floodgate convention (most significant 64 bits 0, least
//!   significant 64 bits the XUID). It never changes when the player renames the gamertag, so
//!   player data and plugin state stay attached to the account, and it cannot collide with the
//!   version-3 UUIDs of offline players.
//! * Name: [`online_player_name`], the prefix plus the gamertag made valid for the Java side
//!   (printable ASCII without spaces, at most [`MAX_NAME_LEN`] characters including the prefix).
//!   Spaces become `_`; every other character outside `A-Z a-z 0-9 _ -` also becomes `_`; what
//!   does not fit is cut. That mapping is lossy, so two accounts can end up with the same name.
//!   The frontend then lets the first one in and refuses the second with a clear message
//!   ([`crate::online::NameRegistry`], case-insensitive). The core itself distinguishes players
//!   by UUID only. A clash with a Java player of the same name is prevented by the prefix
//!   (the default `.` is not a valid Java name character); with an empty prefix it is not
//!   detected here.

use composter_bedrock_protocol::login::md5;
use uuid::Uuid;

/// Longest name a Java client accepts in the player list; prefixed Bedrock names stay within it.
pub const MAX_NAME_LEN: usize = 16;
/// Longest accepted `name_prefix`.
pub const MAX_PREFIX_LEN: usize = 4;

/// Why a display name was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    BadCharacter,
}

impl NameError {
    pub fn message(self) -> &'static str {
        match self {
            NameError::Empty => "Your name is empty",
            NameError::TooLong => "Your name is too long",
            NameError::BadCharacter => "Your name contains characters that are not allowed",
        }
    }
}

/// True when `prefix` can be put in front of a name: printable ASCII without spaces, short.
pub fn is_valid_prefix(prefix: &str) -> bool {
    prefix.len() <= MAX_PREFIX_LEN && prefix.chars().all(|c| c > ' ' && (c as u32) < 127)
}

/// Validates a Bedrock display name and returns the player name (`prefix` + the name with each
/// space replaced by an underscore).
///
/// The rule is that this mapping is injective, so the UUID derived from the player name
/// ([`offline_uuid`]) is a function of the exact original name and two different display names
/// can never end up as the same player. Anything that would make two names collide is refused
/// instead of being altered:
///
/// * letters, digits, single spaces between other characters, and hyphens are allowed;
///   underscores are refused (they are what spaces turn into, so `Two Words` and `Two_Words`
///   would be the same player), as are leading, trailing and doubled spaces;
/// * the prefixed name must fit [`MAX_NAME_LEN`] (a Java client's limit); it is never cut.
pub fn player_name(display_name: &str, prefix: &str) -> Result<String, NameError> {
    if display_name.is_empty() || display_name.chars().all(|c| c == ' ') {
        return Err(NameError::Empty);
    }
    if prefix.chars().count() + display_name.chars().count() > MAX_NAME_LEN {
        return Err(NameError::TooLong);
    }
    let spaces_ok = !display_name.starts_with(' ')
        && !display_name.ends_with(' ')
        && !display_name.contains("  ");
    if !spaces_ok
        || !display_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-')
    {
        return Err(NameError::BadCharacter);
    }
    let mut name = String::from(prefix);
    name.extend(display_name.chars().map(|c| if c == ' ' { '_' } else { c }));
    Ok(name)
}

/// The UUID of an online-mode player: the Floodgate convention, most significant 64 bits zero,
/// least significant 64 bits the XUID.
pub fn online_uuid(xuid: u64) -> Uuid {
    Uuid::from_u64_pair(0, xuid)
}

/// Length of the deterministic base36 disambiguation tag appended when an online gamertag is
/// sanitised or truncated (36^5 = 60,466,176 values, case-insensitively distinct).
const XUID_TAG_LEN: usize = 5;

fn xuid_tag(xuid: u64) -> String {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let digest = md5(&xuid.to_le_bytes());
    let mut n = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8]));
    let mut out = String::with_capacity(XUID_TAG_LEN);
    for _ in 0..XUID_TAG_LEN {
        out.push(ALPHABET[(n % 36) as usize] as char);
        n /= 36;
    }
    out
}

/// The player name of an online-mode gamertag: `prefix` plus the gamertag made valid for the Java
/// side (printable ASCII without spaces, at most [`MAX_NAME_LEN`] characters including `prefix`).
///
/// Gamertags that consist solely of `[A-Za-z0-9-]` and fit within `MAX_NAME_LEN` are kept
/// verbatim (`{prefix}{gamertag}`). Any gamertag that contains other characters (spaces, `_`, `#`,
/// non-ASCII) or must be truncated has non-`[A-Za-z0-9-]` characters replaced by `_` and receives a
/// deterministic `_{tag}` suffix derived from `xuid` (5 lowercase base36 chars). Because unaltered
/// gamertags never contain `_` after `prefix`, altered and unaltered names cannot collide, and
/// distinct Xbox accounts that sanitise or truncate to the same stem remain distinct for
/// name-based OP/ban lists.
pub fn online_player_name(gamertag: &str, prefix: &str, xuid: u64) -> Result<String, NameError> {
    if gamertag.trim().is_empty() {
        return Err(NameError::Empty);
    }
    let room = MAX_NAME_LEN.saturating_sub(prefix.chars().count());
    if room == 0 {
        return Err(NameError::TooLong);
    }
    let is_clean = gamertag.len() <= room
        && gamertag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if is_clean {
        return Ok(format!("{prefix}{gamertag}"));
    }
    let suffix_len = 1 + XUID_TAG_LEN;
    if room <= suffix_len {
        return Err(NameError::TooLong);
    }
    let stem_room = room - suffix_len;
    let mut name = String::from(prefix);
    name.extend(
        gamertag
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .take(stem_room),
    );
    name.push('_');
    name.push_str(&xuid_tag(xuid));
    Ok(name)
}

/// The UUID of an offline-mode player: the MD5 based (version 3) UUID of `"OfflinePlayer:" +
/// name`, the same rule the Java frontend uses, so equal names mean equal identities. Pass the
/// name [`player_name`] returned; that mapping is injective, so this is also one UUID per exact
/// display name.
pub fn offline_uuid(name: &str) -> Uuid {
    let mut bytes = md5(format!("OfflinePlayer:{name}").as_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(player_name("Steve", ".").unwrap(), ".Steve");
        assert_eq!(player_name("Two Words", ".").unwrap(), ".Two_Words");
        assert_eq!(player_name("a-b", "").unwrap(), "a-b");
        // The prefixed name has to fit; nothing is cut.
        assert_eq!(
            player_name("123456789012345", ".").unwrap(),
            ".123456789012345"
        );
        assert_eq!(
            player_name("1234567890123456", "."),
            Err(NameError::TooLong)
        );
        assert_eq!(player_name("1234567890123456", "").unwrap().len(), 16);
        assert_eq!(player_name("", "."), Err(NameError::Empty));
        assert_eq!(player_name("   ", "."), Err(NameError::Empty));
        assert_eq!(player_name("caf\u{e9}", "."), Err(NameError::BadCharacter));
        assert_eq!(player_name("a;b", "."), Err(NameError::BadCharacter));
        assert_eq!(player_name("new\nline", "."), Err(NameError::BadCharacter));
        assert_eq!(
            player_name("\u{202e}evil", "."),
            Err(NameError::BadCharacter)
        );
    }

    #[test]
    fn names_that_would_collide_are_refused() {
        // Space and underscore would both become "_".
        assert!(player_name("Two Words", ".").is_ok());
        assert_eq!(player_name("Two_Words", "."), Err(NameError::BadCharacter));
        // Padding would make "Pad" and " Pad" the same player.
        for padded in [" Pad", "Pad ", "Pa  d", "  Pad  "] {
            assert_eq!(player_name(padded, "."), Err(NameError::BadCharacter));
        }
        // Names that only differ past the length limit are refused, not cut to the same name.
        assert_eq!(
            player_name("1234567890123456", "."),
            Err(NameError::TooLong)
        );
        assert_eq!(
            player_name("123456789012345X", "."),
            Err(NameError::TooLong)
        );
    }

    #[test]
    fn accepted_names_map_to_distinct_players() {
        let alphabet = ['a', 'B', '0', '-', ' '];
        let mut seen = std::collections::HashMap::new();
        let mut accepted = 0;
        // Every string of up to five characters from the alphabet, with a long prefix so that
        // longer ones are refused as well.
        let mut stack = vec![String::new()];
        while let Some(s) = stack.pop() {
            if let Ok(name) = player_name(&s, "xyz") {
                accepted += 1;
                let uuid = offline_uuid(&name);
                if let Some(previous) = seen.insert(uuid, s.clone()) {
                    panic!("{previous:?} and {s:?} are the same player");
                }
            }
            if s.chars().count() < 5 {
                for c in alphabet {
                    stack.push(format!("{s}{c}"));
                }
            }
        }
        assert!(accepted > 100, "{accepted}");
    }

    #[test]
    fn online_uuid_follows_the_floodgate_convention() {
        assert_eq!(
            online_uuid(2_535_428_691_234_567).to_string(),
            "00000000-0000-0000-0009-01f57e7e8f07"
        );
        assert_eq!(
            online_uuid(1).to_string(),
            "00000000-0000-0000-0000-000000000001"
        );
        // Not a version 3 offline UUID, and never nil for a real account.
        assert_ne!(online_uuid(1).get_version_num(), 3);
        assert!(!online_uuid(1).is_nil());
    }

    #[test]
    fn online_names_are_made_valid_for_java() {
        assert_eq!(online_player_name("Steve", ".", 1).unwrap(), ".Steve");
        assert_eq!(online_player_name("a-b", "", 1).unwrap(), "a-b");
        assert_eq!(online_player_name("", ".", 1), Err(NameError::Empty));
        assert_eq!(online_player_name("   ", ".", 1), Err(NameError::Empty));

        // Sanitised / truncated names carry a deterministic XUID suffix and fit within MAX_NAME_LEN.
        let two_words = online_player_name("Two Words", ".", 1001).unwrap();
        assert!(two_words.starts_with(".Two_Words_"), "{two_words:?}");
        assert!(two_words.len() <= MAX_NAME_LEN);
        assert_eq!(
            two_words,
            online_player_name("Two Words", ".", 1001).unwrap(),
            "deterministic for the same account"
        );

        let long_a = online_player_name("ABCDEFGHIJKLMNOPQRS", ".", 1001).unwrap();
        let long_b = online_player_name("ABCDEFGHIJKLMNOPQRS", ".", 1002).unwrap();
        assert_eq!(long_a.len(), MAX_NAME_LEN);
        assert_eq!(long_b.len(), MAX_NAME_LEN);
        assert_ne!(long_a.to_ascii_lowercase(), long_b.to_ascii_lowercase());

        // Distinct accounts whose gamertags sanitise to the same stem do not collide.
        let space = online_player_name("Two Words", ".", 2001).unwrap();
        let under = online_player_name("Two_Words", ".", 2002).unwrap();
        let hash = online_player_name("Two#Words", ".", 2003).unwrap();
        assert_ne!(space.to_ascii_lowercase(), under.to_ascii_lowercase());
        assert_ne!(space.to_ascii_lowercase(), hash.to_ascii_lowercase());
        assert_ne!(under.to_ascii_lowercase(), hash.to_ascii_lowercase());

        // An unaltered gamertag never contains `_` after the prefix, so it cannot collide with
        // a disambiguated name.
        let clean = online_player_name("Steve", ".", 3001).unwrap();
        let with_under = online_player_name("Steve_12345", ".", 3002).unwrap();
        assert_ne!(clean.to_ascii_lowercase(), with_under.to_ascii_lowercase());

        // Every result is a valid Java name.
        for tag in [
            "x",
            "A b c",
            "Steve#1234",
            "caf\u{e9}",
            "a;b\nc",
            "\u{202e}evil",
            "\u{540d}\u{524d}",
            "a".repeat(40).as_str(),
        ] {
            let name = online_player_name(tag, ".", 9999).unwrap();
            assert!(
                name.chars().all(|c| c > ' ' && (c as u32) < 127),
                "{name:?}"
            );
            assert!(name.len() <= MAX_NAME_LEN);
        }
    }

    #[test]
    fn prefixes() {
        assert!(is_valid_prefix("."));
        assert!(is_valid_prefix(""));
        assert!(is_valid_prefix("BE_"));
        assert!(!is_valid_prefix("a b"));
        assert!(!is_valid_prefix("toolong"));
        assert!(!is_valid_prefix("\u{e9}"));
    }

    #[test]
    fn offline_uuid_matches_java_rule() {
        assert_eq!(
            offline_uuid("Notch").to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
        let u = offline_uuid(".Steve");
        assert_eq!(u.get_version_num(), 3);
        assert_eq!(u, offline_uuid(".Steve"));
        assert_ne!(u, offline_uuid(".steve"));
    }
}
