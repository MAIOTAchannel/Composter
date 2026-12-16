//! Clear-sky overworld detector output using the Java 26.3 day timeline.
use super::{Game, blocks::ContainerFate};
use composter_data::blocks;
use composter_world::{BlockPos, BlockState};

pub(super) fn is_detector(state: BlockState) -> bool {
    blocks::name(state) == Some("minecraft:daylight_detector")
}

fn cubic(t: f32, a: f32, b: f32) -> f32 {
    let u = 1.0 - t;
    3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
}

pub(super) fn sky(day: u64) -> (i32, f32) {
    let t = (day % 24_000) as f32;
    let night = 4.0;
    let light = if (133.0..=11_867.0).contains(&t) {
        15.0
    } else if (11_867.0..13_670.0).contains(&t) {
        15.0 - 11.0 * (t - 11_867.0) / 1_803.0
    } else if (13_670.0..=22_330.0).contains(&t) {
        night
    } else {
        night + 11.0 * ((t - 22_330.0).rem_euclid(24_000.0)) / 1_803.0
    };
    // Invert the time coordinate of the sun-angle cubic Bezier before evaluating its angle.
    let phase = (t - 6_000.0).rem_euclid(24_000.0) / 24_000.0;
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..18 {
        let mid = (lo + hi) * 0.5;
        if cubic(mid, 0.362, 0.638) < phase {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let angle = std::f32::consts::TAU * cubic((lo + hi) * 0.5, 0.241, 0.759);
    let noon = if angle < std::f32::consts::PI {
        0.0
    } else {
        std::f32::consts::TAU
    };
    ((15.0 - light) as i32, (angle + (noon - angle) * 0.2).cos())
}

fn signal(raw: u8, environment: (i32, f32), inverted: bool) -> u8 {
    let available = (i32::from(raw) - environment.0).max(0);
    if inverted {
        (15 - available) as u8
    } else {
        ((available as f32 * environment.1).round() as i32).clamp(0, 15) as u8
    }
}

impl Game {
    pub(super) fn tick_daylight_detectors(&mut self) {
        if !self.world.age.is_multiple_of(20) || self.chunks.daylight_detectors.is_empty() {
            return;
        }
        let environment = sky(self.world.time_of_day);
        let positions: Vec<_> = self
            .chunks
            .daylight_detectors
            .values()
            .flatten()
            .copied()
            .collect();
        for pos in positions {
            if let Some(s) = self.block_at(pos) {
                self.set_daylight_signal(pos, s, false, environment);
            }
        }
    }
    pub(super) fn update_daylight_detector(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        toggle: bool,
    ) {
        self.set_daylight_signal(pos, state, toggle, sky(self.world.time_of_day));
    }
    fn set_daylight_signal(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        toggle: bool,
        environment: (i32, f32),
    ) {
        let Some(chunk) = self.chunks.get(pos.chunk()) else {
            return;
        };
        let inverted = blocks::properties(state).any(|p| p == ("inverted", "true")) ^ toggle;
        let power = signal(
            chunk.sky_light((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize),
            environment,
            inverted,
        );
        if let Some(next) = blocks::state_from_properties(
            "minecraft:daylight_detector",
            &[
                ("inverted", if inverted { "true" } else { "false" }),
                ("power", &power.to_string()),
            ],
        ) && next != state
        {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Discard);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a separately supplied local reference fixture"]
    fn clear_sky_matches_official_overworld_through_a_full_day() {
        let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/daylight-reference.tsv")).expect("supply the local reference fixture");
        let mut transitions = source
            .lines()
            .skip(1)
            .map(|row| {
                let mut fields = row.split('\t');
                (
                    fields.next().unwrap().parse::<u64>().unwrap(),
                    fields.next().unwrap().parse::<u8>().unwrap(),
                    fields.next().unwrap().parse::<u8>().unwrap(),
                )
            })
            .peekable();
        let mut expected = (0, 0);
        for t in (0..24000).step_by(20) {
            if let Some(&(start, normal, inverted)) = transitions.peek()
                && start == t
            {
                expected = (normal, inverted);
                transitions.next();
            }
            assert_eq!(
                (signal(15, sky(t), false), signal(15, sky(t), true)),
                expected,
                "tick {t}"
            );
        }
        assert!(transitions.next().is_none());
    }

    #[test]
    fn noon_night_and_shade_have_distinct_direct_and_inverted_outputs() {
        assert_eq!(signal(15, sky(6000), false), 15);
        assert_eq!(signal(15, sky(6000), true), 0);
        assert_eq!(signal(15, sky(18000), false), 0);
        assert_eq!(signal(15, sky(18000), true), 11);
        assert_eq!(signal(3, sky(6000), true), 12);
        assert!(signal(15, sky(0), false) < 15);
    }
}
