//! Conversions between the core's Java-style values and Bedrock's.
//!
//! * Position: the core uses the *feet* position. Bedrock puts a player at its *eye* position,
//!   1.62 blocks higher (dragonfly: `handler_player_auth_input.go` subtracts 1.62 from the client's
//!   position, `finaliseConn` adds 1.62 to the spawn position). This applies to `StartGame`,
//!   `MovePlayer`, `MoveActorAbsolute` and `PlayerAuthInput`. `AddPlayer` is the exception: it
//!   carries the plain feet position (dragonfly `session/world.go` ViewEntity sends `e.Position()` for
//!   AddPlayer, while `entityOffset` adds `NetworkOffset` for the move packets); see
//!   [`to_bedrock_feet`].
//! * Rotation: Bedrock and Java agree (yaw 0 faces +Z, 90 faces -X, pitch +90 looks down), so the
//!   degrees are passed through. Yaw is normalised to `[-180, 180)`. Bedrock has a separate head
//!   yaw, which the core does not track; it always equals the body yaw.

use composter_bedrock_protocol::codec::Vec3;
use composter_bedrock_protocol::packets::game_mode;
use composter_core::session::{GameMode, Position, Rotation};

/// Distance from a player's feet to its eye (and so to its Bedrock position).
pub const EYE_HEIGHT: f64 = 1.62;
const EYE_HEIGHT_F32: f32 = 1.62;

/// Feet position to the Bedrock position of a player.
pub fn to_bedrock_position(p: Position) -> Vec3 {
    Vec3::new(p.x as f32, (p.y + EYE_HEIGHT) as f32, p.z as f32)
}

/// Feet position as an `AddPlayer` wants it: no eye offset.
pub fn to_bedrock_feet(p: Position) -> Vec3 {
    Vec3::new(p.x as f32, p.y as f32, p.z as f32)
}

/// Bedrock player position to the feet position. The subtraction happens in `f32`, the
/// precision the value arrived in, so a round trip of a typical position is exact.
pub fn from_bedrock_position(v: Vec3) -> Position {
    Position {
        x: f64::from(v.x),
        y: f64::from(v.y - EYE_HEIGHT_F32),
        z: f64::from(v.z),
    }
}

fn normalise_yaw(yaw: f32) -> f32 {
    if !yaw.is_finite() {
        return yaw;
    }
    let wrapped = (yaw + 180.0).rem_euclid(360.0) - 180.0;
    // Keep the exact input when it is already in range (rem_euclid may add rounding noise).
    if (-180.0..180.0).contains(&yaw) {
        yaw
    } else {
        wrapped
    }
}

/// `(pitch, yaw, head_yaw)` as the Bedrock packets want them.
pub fn to_bedrock_rotation(r: Rotation) -> (f32, f32, f32) {
    let yaw = normalise_yaw(r.yaw);
    (r.pitch, yaw, yaw)
}

/// Rotation reported by the client (`PlayerAuthInput`).
pub fn from_bedrock_rotation(pitch: f32, yaw: f32) -> Rotation {
    Rotation {
        yaw: normalise_yaw(yaw),
        pitch,
    }
}

pub fn to_bedrock_game_mode(mode: GameMode) -> i32 {
    match mode {
        GameMode::Survival => game_mode::SURVIVAL,
        GameMode::Creative => game_mode::CREATIVE,
        GameMode::Adventure => game_mode::ADVENTURE,
        GameMode::Spectator => game_mode::SPECTATOR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_adds_and_removes_eye_height() {
        let feet = Position {
            x: 0.5,
            y: -60.0,
            z: -3.25,
        };
        let eye = to_bedrock_position(feet);
        assert_eq!(eye, Vec3::new(0.5, -58.38, -3.25));
        assert_eq!(from_bedrock_position(eye), feet);
        let high = Position {
            x: 100.0,
            y: 64.0,
            z: 7.0,
        };
        assert_eq!(to_bedrock_position(high).y, 65.62);
        assert_eq!(from_bedrock_position(to_bedrock_position(high)), high);
    }

    #[test]
    fn rotation_is_passed_through_and_normalised() {
        let r = |yaw, pitch| Rotation { yaw, pitch };
        assert_eq!(to_bedrock_rotation(r(90.0, 30.0)), (30.0, 90.0, 90.0));
        assert_eq!(to_bedrock_rotation(r(-180.0, 0.0)), (0.0, -180.0, -180.0));
        assert_eq!(to_bedrock_rotation(r(270.0, -45.5)), (-45.5, -90.0, -90.0));
        assert_eq!(to_bedrock_rotation(r(180.0, 0.0)).1, -180.0);
        assert_eq!(to_bedrock_rotation(r(-450.0, 0.0)).1, -90.0);
        assert_eq!(from_bedrock_rotation(12.5, -90.0), r(-90.0, 12.5));
        assert_eq!(from_bedrock_rotation(0.0, 360.0), r(0.0, 0.0));
        assert!(from_bedrock_rotation(0.0, f32::NAN).yaw.is_nan());
    }

    #[test]
    fn game_modes() {
        assert_eq!(to_bedrock_game_mode(GameMode::Survival), 0);
        assert_eq!(to_bedrock_game_mode(GameMode::Creative), 1);
        assert_eq!(to_bedrock_game_mode(GameMode::Adventure), 2);
        assert_eq!(to_bedrock_game_mode(GameMode::Spectator), 6);
    }
}
