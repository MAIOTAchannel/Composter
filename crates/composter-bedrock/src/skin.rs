//! Skins for the player list. The client refuses a `PlayerList` entry whose image size does not
//! match its pixel data, so every entry needs a complete skin: players without one get a generated default.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use composter_bedrock_protocol::packets::Skin;
use composter_core::session::Skin as CoreSkin;
use uuid::Uuid;

const SIZE: usize = 64;
// Bedrock validates and resolves identifiers from the serialized geometry, not merely
// the resource patch. Use the stock humanoid geometry names and include both models.
const BUILTIN_GEOMETRY: &[u8] = include_bytes!("skin_geometry/humanoid.json");
/// Skins from the login with more image data than this (all images together) are replaced by the
/// default skin, so one `PlayerList` packet cannot grow beyond what RakNet will carry.
const MAX_OWN_SKIN_BYTES: usize = 512 * 1024;

const SKIN_TONE: [u8; 4] = [0xc6, 0x8e, 0x6a, 0xff];
const SHIRT: [u8; 4] = [0x2f, 0x9b, 0xb5, 0xff];
const PANTS: [u8; 4] = [0x3b, 0x3d, 0x95, 0xff];

fn fill(pixels: &mut [u8], x: usize, y: usize, w: usize, h: usize, colour: [u8; 4]) {
    for row in y..y + h {
        for col in x..x + w {
            let at = (row * SIZE + col) * 4;
            pixels[at..at + 4].copy_from_slice(&colour);
        }
    }
}

/// A 64x64 skin in the classic UV layout (head, body, arms, legs painted in flat colours; the
/// overlay layers stay transparent), using the built-in `geometry.humanoid.custom` model.
pub fn default_skin() -> Skin {
    let mut pixels = vec![0u8; SIZE * SIZE * 4];
    fill(&mut pixels, 0, 0, 32, 16, SKIN_TONE); // head
    fill(&mut pixels, 0, 16, 16, 16, PANTS); // right leg
    fill(&mut pixels, 16, 16, 24, 16, SHIRT); // body
    fill(&mut pixels, 40, 16, 16, 16, SHIRT); // right arm
    fill(&mut pixels, 16, 48, 16, 16, PANTS); // left leg
    fill(&mut pixels, 32, 48, 16, 16, SHIRT); // left arm
    Skin {
        skin_id: "mcs:default".to_owned(),
        resource_patch: br#"{"geometry":{"default":"geometry.humanoid.custom"}}"#.to_vec(),
        image_width: SIZE as u32,
        image_height: SIZE as u32,
        image_data: pixels,
        full_id: "mcs:default".to_owned(),
        arm_size: 1,
        colour: 0xff00_0000,
        primary_user: true,
        override_appearance: true,
        trusted: Some(true),
        geometry: BUILTIN_GEOMETRY.to_vec(),
        ..Skin::default()
    }
}

/// The skin of a Bedrock client as announced in its login, or `None` when it is unusable
/// (inconsistent image sizes, or too large).
pub fn own_skin(login: &composter_bedrock_protocol::login::ClientSkin) -> Option<Skin> {
    validated_skin(login.to_wire_skin())
}

pub(super) fn validated_skin(mut skin: Skin) -> Option<Skin> {
    let consistent = |w: u32, h: u32, data: &[u8]| {
        if w == 0 || h == 0 {
            return w == 0 && h == 0 && data.is_empty();
        }
        (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            == Some(data.len())
    };
    let sizes_ok = consistent(skin.image_width, skin.image_height, &skin.image_data)
        && consistent(skin.cape_width, skin.cape_height, &skin.cape_data)
        && skin
            .animations
            .iter()
            .all(|a| consistent(a.image_width, a.image_height, &a.image_data));
    let total = skin.image_data.len()
        + skin.cape_data.len()
        + skin.geometry.len()
        + skin.animation_data.len()
        + skin.resource_patch.len()
        + skin
            .animations
            .iter()
            .map(|a| a.image_data.len())
            .sum::<usize>();
    if !sizes_ok
        || skin.image_data.is_empty()
        || total > MAX_OWN_SKIN_BYTES
        || skin.to_bytes().len() > MAX_OWN_SKIN_BYTES
    {
        return None;
    }
    // The server accepted this skin in offline mode; tell the other clients to apply it.
    skin.trusted = Some(true);
    skin.override_appearance = true;
    Some(skin)
}

/// Persona models have no corresponding Java UV layout.
pub(super) fn signable_pixels(skin: Option<&Skin>) -> Option<Arc<CoreSkin>> {
    let skin = skin.filter(|s| !s.persona)?;
    let pixels = to_core_skin(skin)?;
    tracing::debug!(
        arm_size = skin.arm_size, slim = pixels.slim,
        width = pixels.width, height = pixels.height,
        "resolved standard Bedrock model for Java"
    );
    Some(pixels)
}

/// Shares classic, legacy and HD humanoid skin pixels with other Bedrock viewers.
pub fn to_core_skin(skin: &Skin) -> Option<Arc<CoreSkin>> {
    if !matches!(
        (skin.image_width, skin.image_height),
        (64, 32 | 64) | (128, 128)
    ) {
        return None;
    }
    if skin.image_data.len() != (skin.image_width * skin.image_height * 4) as usize {
        return None;
    }
    Some(Arc::new(CoreSkin {
        width: skin.image_width,
        height: skin.image_height,
        rgba: skin.image_data.clone(),
        slim: match serde_json::from_slice::<serde_json::Value>(&skin.resource_patch)
            .ok()
            .and_then(|patch| match patch.pointer("/geometry/default")?.as_str()? {
                "geometry.humanoid.customSlim" => Some(true),
                "geometry.humanoid.custom" => Some(false),
                _ => None,
            })
        {
            // An imported classic skin can have a defaulted persona ArmSize. The selected
            // stock render model determines its UV layout. Never infer arbitrary geometry.
            Some(slim) => slim,
            None => skin.arm_size == 0,
        },
    }))
}

/// Converts an edition-neutral [`CoreSkin`] (e.g. from a Java or other Bedrock player) into a
/// Bedrock wire [`Skin`]. Falls back to [`default_skin`] if the pixel buffer size is inconsistent.
pub fn from_core_skin(skin: &CoreSkin, uuid: Uuid) -> Skin {
    let expected = (skin.width as usize)
        .checked_mul(skin.height as usize)
        .and_then(|n| n.checked_mul(4));
    if expected != Some(skin.rgba.len())
        || skin.rgba.is_empty()
        || skin.rgba.len() > MAX_OWN_SKIN_BYTES
    {
        return default_skin();
    }
    // Clients cache skin textures by ID, including across a player rejoining.
    let mut hash = DefaultHasher::new();
    skin.rgba.hash(&mut hash);
    skin.slim.hash(&mut hash);
    let id = format!("mcs:{uuid}:{:016x}", hash.finish());
    let geometry = if skin.slim {
        r#"{"geometry":{"default":"geometry.humanoid.customSlim"}}"#
    } else {
        r#"{"geometry":{"default":"geometry.humanoid.custom"}}"#
    };
    Skin {
        skin_id: id.clone(),
        resource_patch: geometry.as_bytes().to_vec(),
        image_width: skin.width,
        image_height: skin.height,
        image_data: skin.rgba.clone(),
        full_id: id,
        arm_size: if skin.slim { 0 } else { 1 },
        colour: 0,
        premium: true,
        override_appearance: true,
        trusted: Some(true),
        geometry: BUILTIN_GEOMETRY.to_vec(),
        ..Skin::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_bedrock_protocol::login::ClientSkin;

    #[test]
    fn default_skin_is_consistent() {
        let s = default_skin();
        assert_eq!(s.image_data.len(), 64 * 64 * 4);
        assert_eq!(s.cape_data.len() as u32, s.cape_width * s.cape_height * 4);
        assert!(
            std::str::from_utf8(&s.resource_patch)
                .unwrap()
                .contains("geometry")
        );
        // Painted pixels are opaque, the overlay area is transparent.
        assert_eq!(s.image_data[3], 0xff);
        assert_eq!(s.image_data[(40 * 64) * 4 + 3], 0);
    }

    #[test]
    fn player_list_fallback_and_bridged_skins_carry_valid_json() {
        // A retail 2259 client validates both JSON strings when decoding PlayerList,
        // even when ResourcePatch selects a built-in model with no custom geometry.
        let fallback = default_skin();
        let classic = to_core_skin(&fallback).unwrap();
        let mut slim = (*classic).clone();
        slim.slim = true;
        for skin in [
            fallback,
            from_core_skin(&classic, Uuid::from_u128(42)),
            from_core_skin(&slim, Uuid::from_u128(43)),
        ] {
            let skin = Skin::from_bytes(&skin.to_bytes()).unwrap();
            let patch: serde_json::Value = serde_json::from_slice(&skin.resource_patch).unwrap();
            let model = patch.pointer("/geometry/default").and_then(|v| v.as_str()).unwrap();
            let geometry: serde_json::Value = serde_json::from_slice(&skin.geometry).unwrap();
            let models = geometry["minecraft:geometry"].as_array().unwrap();
            assert!(models.iter().any(|g| {
                g.pointer("/description/identifier").and_then(|v| v.as_str()) == Some(model)
                    && g["bones"].as_array().is_some_and(|bones| !bones.is_empty())
            }), "geometry does not contain the model selected by the resource patch: {model}");
        }
    }

    #[test]
    fn own_skin_checks_sizes() {
        let good = ClientSkin {
            skin_id: "x".into(),
            image_width: 2,
            image_height: 2,
            image_data: vec![1; 16],
            ..ClientSkin::default()
        };
        assert!(own_skin(&good).is_some());
        let bad = ClientSkin {
            image_data: vec![1; 15],
            ..good.clone()
        };
        assert!(own_skin(&bad).is_none());
        let huge = ClientSkin {
            image_width: 1024,
            image_height: 1024,
            image_data: vec![0; 1024 * 1024 * 4],
            ..good
        };
        assert!(own_skin(&huge).is_none());
        assert!(own_skin(&ClientSkin::default()).is_none());
    }

    #[test]
    fn hd_skin_is_shared_and_changed_pixels_get_a_new_cache_key() {
        let mut original = default_skin();
        original.image_width = 128;
        original.image_height = 128;
        original.image_data = vec![127; 128 * 128 * 4];
        let mut core = to_core_skin(&original).unwrap();
        let uuid = Uuid::from_u128(42);
        let initial = from_core_skin(&core, uuid);
        assert_eq!(initial.image_data, original.image_data);
        Arc::make_mut(&mut core).rgba[16] ^= 1;
        assert_ne!(from_core_skin(&core, uuid).full_id, initial.full_id);
    }

    #[test]
    fn java_conversion_preserves_explicit_bedrock_arm_geometry() {
        let mut skin = default_skin();
        skin.resource_patch = br#"{"geometry":{"default":"geometry.humanoid.customSlim"}}"#.to_vec();
        assert_eq!(skin.arm_size, 1); // omitted ArmSize defaults to wide
        assert!(signable_pixels(Some(&skin)).unwrap().slim);

        skin.arm_size = 0;
        skin.resource_patch = br#"{"geometry":{"default":"geometry.humanoid.custom"}}"#.to_vec();
        assert!(!signable_pixels(Some(&skin)).unwrap().slim);

        skin.resource_patch = br#"{"geometry":{"default":"geometry.pack.special"}}"#.to_vec();
        assert!(signable_pixels(Some(&skin)).unwrap().slim);
        skin.persona = true;
        assert!(signable_pixels(Some(&skin)).is_none());
    }

    #[test]
    fn core_skin_round_trips_classic_and_slim() {
        let base = default_skin();
        let core = to_core_skin(&base).unwrap();
        assert_eq!((core.width, core.height, core.slim), (64, 64, false));
        let wire = from_core_skin(&core, Uuid::from_u128(42));
        assert_eq!(wire.image_width, 64);
        assert_eq!(wire.image_height, 64);
        assert_eq!(wire.arm_size, 1);
        assert!(
            std::str::from_utf8(&wire.resource_patch)
                .unwrap()
                .contains("custom\"")
        );

        let slim = CoreSkin {
            width: 64,
            height: 64,
            rgba: vec![0xff; 64 * 64 * 4],
            slim: true,
        };
        let wire_slim = from_core_skin(&slim, Uuid::from_u128(43));
        assert_eq!(wire_slim.arm_size, 0);
        assert!(
            std::str::from_utf8(&wire_slim.resource_patch)
                .unwrap()
                .contains("customSlim")
        );
    }
}
