//! Game events (`GameEvent`) and the tags the vibration listeners filter them with.

use composter_world::BlockState;
use uuid::Uuid;

/// A `minecraft:game_event`. `Resonate(n)` is `resonate_1` to `resonate_15`.
/// Some events are never emitted yet (see `docs/parity/game/SCULK.md`); the table is complete
/// because the frequencies and tags are keyed by it.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::game) enum GameEvent {
    BlockActivate,
    BlockAttach,
    BlockChange,
    BlockClose,
    BlockDeactivate,
    BlockDestroy,
    BlockDetach,
    BlockOpen,
    BlockPlace,
    Bounce,
    ContainerClose,
    ContainerOpen,
    Drink,
    Eat,
    ElytraGlide,
    EntityDamage,
    EntityDie,
    EntityDismount,
    EntityInteract,
    EntityMount,
    EntityPlace,
    EntityAction,
    Equip,
    Explode,
    Flap,
    FluidPickup,
    FluidPlace,
    HitGround,
    InstrumentPlay,
    ItemInteractFinish,
    ItemInteractStart,
    JukeboxPlay,
    JukeboxStopPlay,
    LightningStrike,
    NoteBlockPlay,
    PrimeFuse,
    ProjectileLand,
    ProjectileShoot,
    SculkSensorTendrilsClicking,
    Shear,
    Shriek,
    Splash,
    Step,
    Swim,
    Teleport,
    Unequip,
    Resonate(u8),
}

impl GameEvent {
    /// The registry name without the namespace (`GameEvent` key: `block_activate`, `resonate_3`).
    pub(in crate::game) fn key(self) -> String {
        use GameEvent::*;
        let name = match self {
            BlockActivate => "block_activate",
            BlockAttach => "block_attach",
            BlockChange => "block_change",
            BlockClose => "block_close",
            BlockDeactivate => "block_deactivate",
            BlockDestroy => "block_destroy",
            BlockDetach => "block_detach",
            BlockOpen => "block_open",
            BlockPlace => "block_place",
            Bounce => "bounce",
            ContainerClose => "container_close",
            ContainerOpen => "container_open",
            Drink => "drink",
            Eat => "eat",
            ElytraGlide => "elytra_glide",
            EntityDamage => "entity_damage",
            EntityDie => "entity_die",
            EntityDismount => "entity_dismount",
            EntityInteract => "entity_interact",
            EntityMount => "entity_mount",
            EntityPlace => "entity_place",
            EntityAction => "entity_action",
            Equip => "equip",
            Explode => "explode",
            Flap => "flap",
            FluidPickup => "fluid_pickup",
            FluidPlace => "fluid_place",
            HitGround => "hit_ground",
            InstrumentPlay => "instrument_play",
            ItemInteractFinish => "item_interact_finish",
            ItemInteractStart => "item_interact_start",
            JukeboxPlay => "jukebox_play",
            JukeboxStopPlay => "jukebox_stop_play",
            LightningStrike => "lightning_strike",
            NoteBlockPlay => "note_block_play",
            PrimeFuse => "prime_fuse",
            ProjectileLand => "projectile_land",
            ProjectileShoot => "projectile_shoot",
            SculkSensorTendrilsClicking => "sculk_sensor_tendrils_clicking",
            Shear => "shear",
            Shriek => "shriek",
            Splash => "splash",
            Step => "step",
            Swim => "swim",
            Teleport => "teleport",
            Unequip => "unequip",
            Resonate(n) => return format!("resonate_{n}"),
        };
        name.to_owned()
    }
    /// `VibrationSystem.VIBRATION_FREQUENCY_FOR_EVENT` (0 for an event no sensor reacts to).
    pub(in crate::game) fn frequency(self) -> u8 {
        use GameEvent::*;
        match self {
            Step | Swim | Flap => 1,
            ProjectileLand | HitGround | Splash | Bounce => 2,
            ItemInteractFinish | ProjectileShoot | InstrumentPlay => 3,
            EntityAction | ElytraGlide | Unequip => 4,
            EntityDismount | Equip => 5,
            EntityInteract | Shear | EntityMount => 6,
            EntityDamage => 7,
            Drink | Eat => 8,
            ContainerClose | BlockClose | BlockDeactivate | BlockDetach => 9,
            ContainerOpen | BlockOpen | BlockActivate | BlockAttach | PrimeFuse
            | NoteBlockPlay => 10,
            BlockChange => 11,
            BlockDestroy | FluidPickup => 12,
            BlockPlace | FluidPlace => 13,
            EntityPlace | LightningStrike | Teleport => 14,
            EntityDie | Explode => 15,
            Resonate(n) => n.clamp(1, 15),
            ItemInteractStart
            | JukeboxPlay
            | JukeboxStopPlay
            | SculkSensorTendrilsClicking
            | Shriek => 0,
        }
    }

    /// `GameEvent.notificationRadius`.
    pub(in crate::game) fn radius(self) -> i32 {
        match self {
            GameEvent::Shriek => 32,
            GameEvent::JukeboxPlay | GameEvent::JukeboxStopPlay => 10,
            _ => 16,
        }
    }

    /// `#minecraft:vibrations`: everything a sculk sensor can feel.
    pub(in crate::game) fn is_vibration(self) -> bool {
        !matches!(
            self,
            GameEvent::ItemInteractStart
                | GameEvent::JukeboxPlay
                | GameEvent::JukeboxStopPlay
                | GameEvent::SculkSensorTendrilsClicking
                | GameEvent::Shriek
        )
    }

    /// `#minecraft:warden_can_listen`: the vibrations except flapping, plus the shriek and the
    /// tendril clicks.
    pub(in crate::game) fn warden_listens(self) -> bool {
        match self {
            GameEvent::Flap => false,
            GameEvent::Shriek | GameEvent::SculkSensorTendrilsClicking => true,
            other => other.is_vibration(),
        }
    }

    /// `#minecraft:shrieker_can_listen`.
    pub(in crate::game) fn shrieker_listens(self) -> bool {
        self == GameEvent::SculkSensorTendrilsClicking
    }

    /// `#minecraft:ignore_vibrations_sneaking`.
    pub(in crate::game) fn ignored_when_sneaking(self) -> bool {
        matches!(
            self,
            GameEvent::HitGround
                | GameEvent::ProjectileShoot
                | GameEvent::Step
                | GameEvent::Swim
                | GameEvent::ItemInteractStart
                | GameEvent::ItemInteractFinish
        )
    }

    /// `VibrationSystem.getResonanceEventByFrequency`.
    pub(in crate::game) fn resonance(frequency: u8) -> GameEvent {
        GameEvent::Resonate(frequency.clamp(1, 15))
    }
}

/// `GameEvent.Context`: the entity that caused the event (by UUID, a player or a mob, or a
/// projectile), the owner of that projectile, and the block state the event is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::game) struct Source {
    pub entity: Option<Uuid>,
    /// The shooter when `entity` is a projectile (`VibrationInfo.projectileOwnerUuid`).
    pub projectile_owner: Option<Uuid>,
    pub state: Option<BlockState>,
}

impl Source {
    pub(in crate::game) fn none() -> Self {
        Self::default()
    }

    pub(in crate::game) fn entity(uuid: Uuid) -> Self {
        Self {
            entity: Some(uuid),
            ..Self::default()
        }
    }

    /// A projectile (which is no actor) that hit something: the vibration is attributed to its
    /// owner (`VibrationSystem.Listener`: `projectileOwner`).
    pub(in crate::game) fn projectile(owner: Option<Uuid>) -> Self {
        Self {
            entity: None,
            projectile_owner: owner,
            state: None,
        }
    }

    pub(in crate::game) fn entity_state(uuid: Uuid, state: BlockState) -> Self {
        Self {
            entity: Some(uuid),
            projectile_owner: None,
            state: Some(state),
        }
    }
}
