//! A mob effect instance, the part of an entity that is stored and synchronised
//! (`MobEffectInstance`). The effect is a protocol id of the `minecraft:mob_effect` registry
//! (see `composter_data::alchemy`).

/// `MobEffectInstance.INFINITE_DURATION`.
pub const INFINITE_DURATION: i32 = -1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectInstance {
    pub effect: u8,
    /// `0..=255` (displayed as level `amplifier + 1`).
    pub amplifier: u8,
    /// Remaining ticks, or [`INFINITE_DURATION`].
    pub duration: i32,
    pub ambient: bool,
    pub show_particles: bool,
    pub show_icon: bool,
    /// A weaker effect of the same kind that takes over when this one runs out.
    pub hidden: Option<Box<EffectInstance>>,
}

impl EffectInstance {
    pub fn new(effect: u8, duration: i32, amplifier: u8) -> Self {
        Self {
            effect,
            amplifier,
            duration,
            ambient: false,
            show_particles: true,
            show_icon: true,
            hidden: None,
        }
    }

    pub fn is_infinite(&self) -> bool {
        self.duration == INFINITE_DURATION
    }

    /// `endsWithin`.
    pub fn ends_within(&self, ticks: i32) -> bool {
        !self.is_infinite() && self.duration <= ticks
    }

    fn shorter_than(&self, other: &Self) -> bool {
        !self.is_infinite() && (self.duration < other.duration || other.is_infinite())
    }

    fn copy_details(&mut self, other: &Self) {
        self.duration = other.duration;
        self.amplifier = other.amplifier;
        self.ambient = other.ambient;
        self.show_particles = other.show_particles;
        self.show_icon = other.show_icon;
    }

    /// `MobEffectInstance.update`: merges a newly added instance of the same effect into this
    /// one. True when what the entity shows changed.
    pub fn update(&mut self, take_over: &Self) -> bool {
        let mut changed = false;
        if take_over.amplifier > self.amplifier {
            if take_over.shorter_than(self) {
                let previous = self.hidden.take();
                let mut hidden = Box::new(Self {
                    hidden: None,
                    ..self.clone()
                });
                hidden.hidden = previous;
                self.hidden = Some(hidden);
            }
            self.amplifier = take_over.amplifier;
            self.duration = take_over.duration;
            changed = true;
        } else if self.shorter_than(take_over) {
            if take_over.amplifier == self.amplifier {
                self.duration = take_over.duration;
                changed = true;
            } else if let Some(hidden) = &mut self.hidden {
                hidden.update(take_over);
            } else {
                self.hidden = Some(Box::new(Self {
                    hidden: None,
                    ..take_over.clone()
                }));
            }
        }
        if (!take_over.ambient && self.ambient) || changed {
            self.ambient = take_over.ambient;
            changed = true;
        }
        if take_over.show_particles != self.show_particles {
            self.show_particles = take_over.show_particles;
            changed = true;
        }
        if take_over.show_icon != self.show_icon {
            self.show_icon = take_over.show_icon;
            changed = true;
        }
        changed
    }

    /// `tickDownDuration` (also for the hidden effect).
    pub fn tick_down(&mut self) {
        if let Some(hidden) = &mut self.hidden {
            hidden.tick_down();
        }
        if !self.is_infinite() && self.duration != 0 {
            self.duration -= 1;
        }
    }

    /// `downgradeToHiddenEffect`: true when the hidden effect took over.
    pub fn downgrade(&mut self) -> bool {
        if self.duration == 0
            && let Some(hidden) = self.hidden.take()
        {
            self.copy_details(&hidden);
            self.hidden = hidden.hidden;
            return true;
        }
        false
    }

    pub fn has_remaining_duration(&self) -> bool {
        self.is_infinite() || self.duration > 0
    }

    /// `withScaledDuration`.
    pub fn with_scaled_duration(&self, scale: f32) -> Self {
        let mut copy = self.clone();
        if !copy.is_infinite() && copy.duration != 0 {
            copy.duration = ((copy.duration as f32 * scale).floor() as i32).max(1);
        }
        copy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stronger_shorter_effect_hides_the_weaker_longer_one() {
        let mut current = EffectInstance::new(0, 1000, 0);
        assert!(current.update(&EffectInstance::new(0, 200, 1)));
        assert_eq!((current.amplifier, current.duration), (1, 200));
        let hidden = current.hidden.as_ref().expect("hidden effect");
        assert_eq!((hidden.amplifier, hidden.duration), (0, 1000));
        for _ in 0..200 {
            current.tick_down();
        }
        assert!(current.downgrade());
        assert_eq!((current.amplifier, current.duration), (0, 800));
    }

    #[test]
    fn longer_same_level_extends_and_shorter_is_ignored() {
        let mut current = EffectInstance::new(0, 100, 0);
        assert!(current.update(&EffectInstance::new(0, 300, 0)));
        assert_eq!(current.duration, 300);
        assert!(!current.update(&EffectInstance::new(0, 50, 0)));
        assert_eq!(current.duration, 300);
    }
}
