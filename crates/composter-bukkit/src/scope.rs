//! Scoped access to the core for native methods.
//!
//! # Problem
//!
//! The host hands the extension a `&mut dyn CoreApi` that is only valid for the duration of one
//! `Extension` call, but the Java side reaches the core through JNI `native` methods, which are
//! plain `extern "system"` functions with no way to receive that reference as an argument.
//!
//! # Solution
//!
//! For exactly the duration of each call into Java, the reference is parked in a thread-local
//! slot ([`enter`]). A native method borrows it back out ([`with_core`]) for the duration of
//! one `CoreApi` call. The slot is thread-local, which gives the "primary thread only" rule for
//! free: any other thread (a plugin's async worker, say) sees an idle slot and the native throws
//! `IllegalStateException`.
//!
//! # Soundness
//!
//! The slot is a three-state machine: `Idle` -> `Lent(ptr)` (inside [`enter`]) -> `InUse`
//! (inside a [`with_core`] closure) -> back to `Lent` -> ... -> `Idle`.
//!
//! * While `Lent` or `InUse`, the `&mut dyn CoreApi` passed to [`enter`] is not touched by
//!   `enter`'s caller (it is blocked inside `f`), so the raw pointer is the only live path to
//!   the object: there is never more than one `&mut` in use at a time.
//! * [`with_core`] moves the slot to `InUse` *before* creating the `&mut`, and restores `Lent`
//!   afterwards (also on unwind). A native that re-enters Java (a plugin callback fired by the
//!   core, which the contract forbids but we do not rely on) and then calls a native again finds
//!   `InUse` and fails with an exception instead of creating a second `&mut`. Likewise a nested
//!   [`enter`] is refused while the slot is not `Idle`.
//! * Java calling a native, which calls Java (never happens: natives only call `CoreApi`), then a
//!   native again, is therefore sequential: each native borrows the pointer only for the span of
//!   one `CoreApi` call and releases it before returning to Java.
//! * The pointer never outlives `enter`: a drop guard resets the slot to `Idle` on every exit
//!   path, including panics, before the original `&mut` becomes usable again.

use std::cell::Cell;
use std::ptr::NonNull;

use composter_core::extension::CoreApi;

#[derive(Clone, Copy)]
enum Slot {
    Idle,
    Lent(NonNull<dyn CoreApi>),
    InUse,
}

thread_local! {
    static SLOT: Cell<Slot> = const { Cell::new(Slot::Idle) };
}

/// Why a native method could not reach the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AccessError {
    /// Not on the tick thread, or the core is not inside an extension call.
    #[error(
        "the server core is only accessible on the primary (tick) thread while the server is \
         calling into the plugin host; this call came from another thread or from outside a \
         server call"
    )]
    NotInScope,
    /// A native method re-entered while another core call was still running.
    #[error("re-entrant access to the server core is not allowed")]
    Reentrant,
}

/// Makes `api` reachable from natives on this thread while `f` runs.
///
/// Returns `Err` without running `f` if a scope is already active on this thread.
pub(crate) fn enter<R>(api: &mut dyn CoreApi, f: impl FnOnce() -> R) -> Result<R, AccessError> {
    if !matches!(SLOT.get(), Slot::Idle) {
        return Err(AccessError::Reentrant);
    }
    // SAFETY: only the trait-object lifetime bound is erased (`dyn CoreApi + '_` to
    // `dyn CoreApi + 'static`); the layout is identical. The erased pointer is stored in a
    // thread-local that `Reset` clears before this function returns or unwinds, so it is never
    // dereferenced after `api`'s real lifetime ends (see the module docs).
    let ptr: NonNull<dyn CoreApi> = unsafe {
        std::mem::transmute::<NonNull<dyn CoreApi + '_>, NonNull<dyn CoreApi>>(NonNull::from(api))
    };
    SLOT.set(Slot::Lent(ptr));
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            SLOT.set(Slot::Idle);
        }
    }
    let _reset = Reset;
    Ok(f())
}

/// Runs `f` with the core, if this thread is inside [`enter`] and no other core call is running.
pub(crate) fn with_core<R>(f: impl FnOnce(&mut dyn CoreApi) -> R) -> Result<R, AccessError> {
    let mut ptr = match SLOT.get() {
        Slot::Lent(ptr) => ptr,
        Slot::InUse => return Err(AccessError::Reentrant),
        Slot::Idle => return Err(AccessError::NotInScope),
    };
    SLOT.set(Slot::InUse);
    struct Restore(NonNull<dyn CoreApi>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SLOT.set(Slot::Lent(self.0));
        }
    }
    let _restore = Restore(ptr);
    // SAFETY: the slot was `Lent`, so we are inside `enter` and the pointee is alive and
    // exclusively ours: `enter`'s caller is blocked, and the slot is `InUse` until `_restore`
    // drops, so no second reference can be created meanwhile (see the module docs).
    Ok(f(unsafe { ptr.as_mut() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_core::extension::{ContainerId, EntitySnapshot, PlayerSnapshot};
    use composter_core::session::{
        CommandInfo, GameMode, ItemStack, Position, Rotation, Sidebar, Slot as InvSlot, Velocity,
    };
    use composter_world::{BlockPos, BlockState, Difficulty};
    use uuid::Uuid;

    #[derive(Default)]
    struct Dummy {
        broadcasts: Vec<String>,
    }

    impl CoreApi for Dummy {
        fn max_players(&self) -> u32 {
            7
        }
        fn current_tick(&self) -> u64 {
            0
        }
        fn request_shutdown(&mut self) {}
        fn save_all(&mut self) {}
        fn set_commands(&mut self, _: Vec<CommandInfo>) {}
        fn is_op(&self, _: Uuid) -> bool {
            false
        }
        fn set_op(&mut self, _: Uuid, _: &str, _: bool) {}

        fn world_name(&self) -> String {
            String::new()
        }
        fn world_seed(&self) -> i64 {
            0
        }
        fn world_spawn(&self) -> Position {
            Position {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            }
        }
        fn set_world_spawn(&mut self, _: Position) {}
        fn world_spawn_rotation(&self) -> Rotation {
            Rotation::default()
        }
        fn set_world_spawn_with_rotation(&mut self, _: Position, _: Rotation) -> bool {
            false
        }
        fn difficulty(&self) -> Difficulty {
            Difficulty::default()
        }
        fn set_difficulty(&mut self, _: Difficulty) {}
        fn time(&self) -> (u64, u64) {
            (0, 0)
        }
        fn set_time_of_day(&mut self, _: u64) {}
        fn weather(&self) -> composter_world::persist::WeatherState {
            Default::default()
        }
        fn set_weather_state(&mut self, _: composter_world::persist::WeatherState) {}
        fn block(&mut self, _: BlockPos) -> BlockState {
            BlockState::AIR
        }
        fn set_block(&mut self, _: BlockPos, _: BlockState) -> bool {
            false
        }
        fn highest_block_y(&mut self, _: i32, _: i32) -> Option<i32> {
            None
        }
        fn play_sound(&mut self, _: Position, _: &str, _: f32, _: f32) {}

        fn entities(&self) -> Vec<EntitySnapshot> {
            Vec::new()
        }
        fn entity(&self, _: i32) -> Option<EntitySnapshot> {
            None
        }
        fn spawn_item(&mut self, _: Position, _: ItemStack, _: Velocity) -> Option<i32> {
            None
        }
        fn remove_entity(&mut self, _: i32) -> bool {
            false
        }
        fn teleport_entity(&mut self, _: i32, _: Position) -> bool {
            false
        }
        fn set_entity_velocity(&mut self, _: i32, _: Velocity) -> bool {
            false
        }
        fn set_entity_item(&mut self, _: i32, _: ItemStack) -> bool {
            false
        }

        fn online_players(&self) -> Vec<PlayerSnapshot> {
            Vec::new()
        }
        fn player(&self, _: Uuid) -> Option<PlayerSnapshot> {
            None
        }
        fn send_message(&mut self, _: Uuid, _: &str) -> bool {
            false
        }
        fn broadcast_message(&mut self, text: &str) {
            self.broadcasts.push(text.to_owned());
        }
        fn send_action_bar(&mut self, _: Uuid, _: &str) -> bool {
            false
        }
        fn send_title(&mut self, _: Uuid, _: &str, _: &str, _: u32, _: u32, _: u32) -> bool {
            false
        }
        fn play_sound_to(&mut self, _: Uuid, _: Position, _: &str, _: f32, _: f32) -> bool {
            false
        }
        fn kick(&mut self, _: Uuid, _: &str) -> bool {
            false
        }
        fn teleport(&mut self, _: Uuid, _: Position, _: Rotation) -> bool {
            false
        }
        fn set_velocity(&mut self, _: Uuid, _: Velocity) -> bool {
            false
        }
        fn set_game_mode(&mut self, _: Uuid, _: GameMode) -> bool {
            false
        }
        fn set_health(&mut self, _: Uuid, _: f32) -> bool {
            false
        }
        fn damage(&mut self, _: Uuid, _: f32) -> bool {
            false
        }
        fn set_food(&mut self, _: Uuid, _: u8, _: f32) -> bool {
            false
        }
        fn experience(&self, _: Uuid) -> Option<(i32, f32, i32)> {
            None
        }
        fn set_experience(&mut self, _: Uuid, _: i32, _: f32, _: i32) -> bool {
            false
        }
        fn give_experience(&mut self, _: Uuid, _: i32) -> bool {
            false
        }
        fn give_experience_levels(&mut self, _: Uuid, _: i32) -> bool {
            false
        }
        fn set_player_list_name(&mut self, _: Uuid, _: Option<&str>) -> bool {
            false
        }
        fn set_player_list_header_footer(&mut self, _: Uuid, _: &str, _: &str) -> bool {
            false
        }
        fn set_sidebar(&mut self, _: Uuid, _: Option<Sidebar>) -> bool {
            false
        }

        fn inventory(&self, _: Uuid) -> Option<Vec<Option<ItemStack>>> {
            None
        }
        fn slot(&self, _: Uuid, _: InvSlot) -> Option<Option<ItemStack>> {
            None
        }
        fn set_slot(&mut self, _: Uuid, _: InvSlot, _: Option<ItemStack>) -> bool {
            false
        }
        fn give_item(&mut self, _: Uuid, _: ItemStack) -> Option<u8> {
            None
        }
        fn set_held_slot(&mut self, _: Uuid, _: u8) -> bool {
            false
        }

        fn create_container(&mut self, _: u8, _: &str) -> Option<ContainerId> {
            None
        }
        fn remove_container(&mut self, _: ContainerId) -> bool {
            false
        }
        fn block_container(&mut self, _: BlockPos) -> Option<ContainerId> {
            None
        }
        fn container_items(&self, _: ContainerId) -> Option<Vec<Option<ItemStack>>> {
            None
        }
        fn set_container_slot(&mut self, _: ContainerId, _: u8, _: Option<ItemStack>) -> bool {
            false
        }
        fn container_viewers(&self, _: ContainerId) -> Vec<Uuid> {
            Vec::new()
        }
        fn open_container(&mut self, _: Uuid, _: ContainerId) -> bool {
            false
        }
        fn open_crafting_table(&mut self, _: Uuid) -> bool {
            false
        }
        fn close_container(&mut self, _: Uuid) -> bool {
            false
        }
        fn open_container_of(&self, _: Uuid) -> Option<ContainerId> {
            None
        }
    }

    #[test]
    fn idle_thread_has_no_access() {
        assert_eq!(with_core(|_| ()).unwrap_err(), AccessError::NotInScope);
    }

    #[test]
    fn access_only_inside_enter_and_is_cleared_afterwards() {
        let mut dummy = Dummy::default();
        let seen = enter(&mut dummy, || {
            with_core(|api| {
                api.broadcast_message("hi");
                api.max_players()
            })
        })
        .unwrap()
        .unwrap();
        assert_eq!(seen, 7);
        assert_eq!(dummy.broadcasts, ["hi"]);
        assert_eq!(with_core(|_| ()).unwrap_err(), AccessError::NotInScope);
    }

    #[test]
    fn nested_access_and_nested_enter_are_refused() {
        let mut dummy = Dummy::default();
        let mut other = Dummy::default();
        enter(&mut dummy, || {
            let nested = with_core(|_| with_core(|_| ()).unwrap_err()).unwrap();
            assert_eq!(nested, AccessError::Reentrant);
            assert!(enter(&mut other, || ()).is_err());
            // The slot is usable again after the refused attempts.
            assert!(with_core(|_| ()).is_ok());
        })
        .unwrap();
    }

    #[test]
    fn other_threads_have_no_access() {
        let mut dummy = Dummy::default();
        enter(&mut dummy, || {
            let result = std::thread::spawn(|| with_core(|_| ()).unwrap_err())
                .join()
                .unwrap();
            assert_eq!(result, AccessError::NotInScope);
        })
        .unwrap();
    }

    #[test]
    fn slot_is_reset_after_a_panic() {
        let mut dummy = Dummy::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            enter(&mut dummy, || panic!("boom")).unwrap();
        }));
        assert!(result.is_err());
        assert_eq!(with_core(|_| ()).unwrap_err(), AccessError::NotInScope);
    }
}
