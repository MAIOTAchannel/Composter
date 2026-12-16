//! The `dev.composter.bridge.Natives` methods, implemented against [`crate::scope`].
//!
//! Every method except `log` and `jvm_exiting` reaches the core through
//! [`crate::scope::with_core`] and throws `IllegalStateException` when called off the primary
//! thread or outside an extension call.
//!
//! # A panic in the core is never swallowed
//!
//! `jni`'s `native_method!` turns an unwinding panic into a Java `RuntimeException`, which a
//! plugin's (or the Bukkit API's) `catch (Throwable)` would swallow, leaving the server ticking
//! on a possibly half-mutated core. So [`core`] catches the unwind itself, parks the payload in a
//! thread-local "poisoned" slot and throws `dev.composter.bridge.HostPanic` (an `Error` the bridge's
//! own catch blocks rethrow). While the slot is occupied every further native on this thread
//! throws `HostPanic` without touching the core. Once the outermost Java call returns to Rust,
//! [`resume_poison`] re-raises the original payload on the Rust side, whatever Java did with
//! the exception, and the core's catch at the `Extension` boundary disables the extension.

use std::any::Any;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex};

use jni::errors::{Error, Result};
use jni::objects::{JClass, JDoubleArray, JIntArray, JLongArray, JObject, JObjectArray, JString};
use jni::sys::{jboolean, jdouble, jfloat, jint, jlong};
use jni::{Env, NativeMethod, jni_str, native_method};
use composter_core::extension::{ContainerId, CoreApi, ItemState, SoundOptions};
use composter_core::session::{
    BossBarColor, BossBarOverlay, BossBarUpdate, CommandInfo, EntityKind, EntityStatus,
    EquipmentSlot, Face, GameMode, Hand, ItemStack, Position, Rotation, Sidebar, Velocity,
    ViewUpdate,
};
use composter_world::{
    BlockEntity, BlockPos, BlockState, Component, Difficulty, Dimension, Sign, SignText,
};
use uuid::Uuid;

use crate::codec::{
    PackedStacks, StackDecodeError, decode_game_mode, decode_single_stack, decode_slot,
    encode_stack, encode_stacks, entity_state_array, player_state_array,
};
use crate::scope;

thread_local! {
    /// The payload of a panic that happened in core code reached through a native.
    static POISON: RefCell<Option<Box<dyn Any + Send>>> = const { RefCell::new(None) };
}

/// Remembers a panic payload (the first one wins) until [`resume_poison`] re-raises it.
fn poison(payload: Box<dyn Any + Send>) {
    POISON.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = Some(payload);
        }
    });
}

fn is_poisoned() -> bool {
    POISON.with_borrow(Option::is_some)
}

/// Re-raises a panic that a native caught, if there is one. Called by [`crate::jvm::Jvm`] after
/// every top-level call into Java, so the panic reaches the `Extension` call boundary.
pub(crate) fn resume_poison() {
    if let Some(payload) = POISON.take() {
        resume_unwind(payload);
    }
}

/// Runs `f` with the core or throws `IllegalStateException` into the calling Java thread. A panic
/// inside `f` poisons the thread (see the module docs) and throws `HostPanic`.
fn core<R>(env: &mut Env<'_>, f: impl FnOnce(&mut dyn CoreApi) -> R) -> Result<R> {
    let host_panic = jni_str!("dev/composter/bridge/HostPanic");
    if is_poisoned() {
        return Err(throw(
            env,
            host_panic,
            "the server core panicked earlier in this call; it is no longer reachable",
        ));
    }
    match catch_unwind(AssertUnwindSafe(|| scope::with_core(f))) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(throw(
            env,
            jni_str!("java/lang/IllegalStateException"),
            &error.to_string(),
        )),
        Err(payload) => {
            let message = payload_text(payload.as_ref());
            tracing::error!("the server core panicked inside a plugin call: {message}");
            poison(payload);
            Err(throw(
                env,
                host_panic,
                &format!("the server core panicked: {message}"),
            ))
        }
    }
}

fn payload_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".to_owned())
}

/// Throws and returns the error to propagate (`JavaException` once the throw succeeded).
fn throw(env: &mut Env<'_>, class: &jni::strings::JNIStr, message: &str) -> Error {
    match env.throw_new(class, jni::strings::JNIString::new(message)) {
        Ok(()) => Error::JavaException,
        Err(error) => error,
    }
}

fn illegal_arg(env: &mut Env<'_>, message: &str) -> Error {
    throw(env, jni_str!("java/lang/IllegalArgumentException"), message)
}

fn text(env: &mut Env<'_>, s: &JString<'_>) -> Result<String> {
    s.try_to_string(env)
}

fn opt_text(env: &mut Env<'_>, s: &JString<'_>) -> Result<Option<String>> {
    if s.is_null() {
        Ok(None)
    } else {
        Ok(Some(text(env, s)?))
    }
}

fn uuid(env: &mut Env<'_>, s: &JString<'_>) -> Result<Uuid> {
    let raw = text(env, s)?;
    match Uuid::parse_str(&raw) {
        Ok(id) => Ok(id),
        Err(_) => Err(illegal_arg(env, &format!("not a UUID: {raw}"))),
    }
}

fn container_id(raw: jlong) -> Option<ContainerId> {
    u64::try_from(raw).ok().map(ContainerId)
}

pub(crate) fn string_array<'local>(
    env: &mut Env<'local>,
    items: &[Option<&str>],
) -> Result<JObjectArray<'local, JString<'local>>> {
    let empty = JString::from_str(env, "")?;
    let array = JObjectArray::<JString>::new(env, items.len(), &empty)?;
    env.delete_local_ref(empty);
    for (i, item) in items.iter().enumerate() {
        let value = match item {
            Some(s) => JString::from_str(env, s)?,
            None => JString::null(),
        };
        let res = array.set_element(env, i, &value);
        env.delete_local_ref(value);
        res?;
    }
    Ok(array)
}

pub(crate) fn string_array_from_owned<'local>(
    env: &mut Env<'local>,
    items: &[String],
) -> Result<JObjectArray<'local, JString<'local>>> {
    let refs: Vec<Option<&str>> = items.iter().map(|s| Some(s.as_str())).collect();
    string_array(env, &refs)
}

pub(crate) fn read_string_array(
    env: &mut Env<'_>,
    array: &JObjectArray<'_, JString<'_>>,
) -> Result<Vec<String>> {
    let len = array.len(env)?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let elem = array.get_element(env, i)?;
        let s = text(env, &elem);
        env.delete_local_ref(elem);
        out.push(s?);
    }
    Ok(out)
}

pub(crate) fn int_array<'local>(
    env: &mut Env<'local>,
    values: &[i32],
) -> Result<JIntArray<'local>> {
    let array = JIntArray::new(env, values.len())?;
    if !values.is_empty() {
        array.set_region(env, 0, values)?;
    }
    Ok(array)
}

fn read_int_array(env: &mut Env<'_>, array: &JIntArray<'_>) -> Result<Vec<i32>> {
    let len = array.len(env)?;
    let mut out = vec![0; len];
    if len > 0 {
        array.get_region(env, 0, &mut out)?;
    }
    Ok(out)
}

fn long_array<'local>(env: &mut Env<'local>, values: &[i64]) -> Result<JLongArray<'local>> {
    let array = JLongArray::new(env, values.len())?;
    if !values.is_empty() {
        array.set_region(env, 0, values)?;
    }
    Ok(array)
}

fn double_array<'local>(env: &mut Env<'local>, values: &[f64]) -> Result<JDoubleArray<'local>> {
    let array = JDoubleArray::new(env, values.len())?;
    if !values.is_empty() {
        array.set_region(env, 0, values)?;
    }
    Ok(array)
}

fn packed_to_object_array<'local>(
    env: &mut Env<'local>,
    packed: &PackedStacks,
) -> Result<JObjectArray<'local, JObject<'local>>> {
    let ints = int_array(env, &packed.ints)?;
    let strs = string_array_from_owned(env, &packed.strs)?;
    let out = JObjectArray::<JObject>::new(env, 2, JObject::null())?;
    out.set_element(env, 0, &ints)?;
    out.set_element(env, 1, &strs)?;
    Ok(out)
}

/// Decodes a packed single stack passed from Java.
///
/// - `Ok(Some(opt_stack))`: well-formed stack (present or empty).
/// - `Ok(None)`: well-formed wire layout, but a numeric field was outside the valid range.
/// - `Err(_)`: JNI error or malformed layout (`IllegalArgumentException` thrown).
fn decode_single_stack_jni(
    env: &mut Env<'_>,
    ints: &JIntArray<'_>,
    strs: &JObjectArray<'_, JString<'_>>,
) -> Result<Option<Option<ItemStack>>> {
    let ints = read_int_array(env, ints)?;
    let strs = read_string_array(env, strs)?;
    match decode_single_stack(&ints, &strs) {
        Ok(stack) => Ok(Some(stack)),
        Err(StackDecodeError::InvalidValue) => Ok(None),
        Err(StackDecodeError::Malformed(msg)) => Err(illegal_arg(env, msg)),
    }
}

// ================================================================== server

fn online_player_ids<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
) -> Result<JObjectArray<'l, JString<'l>>> {
    let ids: Vec<String> = core(env, |api| {
        api.online_players()
            .iter()
            .map(|p| p.profile.uuid.to_string())
            .collect()
    })?;
    string_array_from_owned(env, &ids)
}

fn player_name<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: JString<'l>) -> Result<JString<'l>> {
    let id = uuid(env, &id)?;
    let name = core(env, |api| api.player(id).map(|p| p.profile.name))?;
    match name {
        Some(name) => JString::from_str(env, name),
        None => Ok(JString::null()),
    }
}

fn player_state<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
) -> Result<JDoubleArray<'l>> {
    let id = uuid(env, &id)?;
    let snapshot = core(env, |api| api.player(id))?;
    match snapshot {
        Some(s) => double_array(env, &player_state_array(&s)),
        None => Ok(JDoubleArray::null()),
    }
}

fn max_players<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<jint> {
    let max = core(env, |api| api.max_players())?;
    Ok(jint::try_from(max).unwrap_or(jint::MAX))
}

fn current_tick<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<jlong> {
    let tick = core(env, |api| api.current_tick())?;
    Ok(jlong::try_from(tick).unwrap_or(jlong::MAX))
}

fn request_shutdown<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<()> {
    core(env, |api| api.request_shutdown())
}

fn save_all<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<()> {
    core(env, |api| api.save_all())
}

fn console_message<'l>(env: &mut Env<'l>, _class: JClass<'l>, message: JString<'l>) -> Result<()> {
    let message = text(env, &message)?;
    core(env, |api| api.console_message(&message))
}

fn set_commands<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    names: JObjectArray<'l, JString<'l>>,
    descriptions: JObjectArray<'l, JString<'l>>,
) -> Result<()> {
    let names = read_string_array(env, &names)?;
    let descriptions = read_string_array(env, &descriptions)?;
    if names.len() != descriptions.len() {
        return Err(illegal_arg(
            env,
            "names and descriptions arrays must have the same length",
        ));
    }
    let commands: Vec<CommandInfo> = names
        .into_iter()
        .zip(descriptions)
        .map(|(name, description)| CommandInfo {
            name,
            description,
            is_extension: true,
            requires_permission: true,
        })
        .collect();
    core(env, |api| api.set_commands(commands))
}

fn set_command_permissions<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    labels: JObjectArray<'l, JString<'l>>,
) -> Result<()> {
    let id = uuid(env, &id)?;
    let labels = read_string_array(env, &labels)?;
    core(env, |api| api.set_command_permissions(id, labels))
}

fn is_op<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: JString<'l>) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| api.is_op(id))
}

fn set_op<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    name: JString<'l>,
    op: jboolean,
) -> Result<()> {
    let id = uuid(env, &id)?;
    let name = text(env, &name)?;
    core(env, |api| api.set_op(id, &name, op))
}

/// What the host does when the JVM is exiting; see [`crate::BukkitConfig::on_jvm_exit`].
static EXIT_HOOK: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

/// Installs (or clears) the callback behind `Natives.jvmExiting`.
pub(crate) fn set_exit_hook(hook: Option<Arc<dyn Fn() + Send + Sync>>) {
    *EXIT_HOOK.lock().unwrap_or_else(|e| e.into_inner()) = hook;
}

/// Called by the JVM shutdown hook (on a Java thread, never the tick thread's call stack unless
/// the plugin exited from there). Works on any thread: it never touches the core.
fn jvm_exiting<'l>(_env: &mut Env<'l>, _class: JClass<'l>) -> Result<()> {
    let hook = EXIT_HOOK.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match hook {
        Some(hook) => {
            tracing::warn!("the JVM is exiting (System.exit?); asking the server to stop");
            hook();
        }
        None => tracing::warn!("the JVM is exiting and no host callback is configured"),
    }
    Ok(())
}

/// Works on any thread: never touches the core.
fn log<'l>(env: &mut Env<'l>, _class: JClass<'l>, level: jint, message: JString<'l>) -> Result<()> {
    let message = text(env, &message)?;
    match level {
        5.. => tracing::error!(target: "composter_bukkit::java", "{message}"),
        4 => tracing::warn!(target: "composter_bukkit::java", "{message}"),
        3 => tracing::info!(target: "composter_bukkit::java", "{message}"),
        2 => tracing::debug!(target: "composter_bukkit::java", "{message}"),
        _ => tracing::trace!(target: "composter_bukkit::java", "{message}"),
    }
    Ok(())
}

// ================================================================== world

fn world_name<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<JString<'l>> {
    let name = core(env, |api| api.world_name())?;
    JString::from_str(env, name)
}

fn world_seed<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<jlong> {
    core(env, |api| api.world_seed())
}

fn world_spawn<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<JDoubleArray<'l>> {
    let (p, r) = core(env, |api| (api.world_spawn(), api.world_spawn_rotation()))?;
    double_array(env, &[p.x, p.y, p.z, f64::from(r.yaw), f64::from(r.pitch)])
}

fn set_world_spawn<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jdouble,
    y: jdouble,
    z: jdouble,
    yaw: jfloat,
    pitch: jfloat,
) -> Result<jboolean> {
    core(env, |api| {
        jboolean::from(
            api.set_world_spawn_with_rotation(Position { x, y, z }, Rotation { yaw, pitch }),
        )
    })
}

fn difficulty<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<jint> {
    core(env, |api| api.difficulty() as jint)
}

fn set_difficulty<'l>(env: &mut Env<'l>, _class: JClass<'l>, difficulty: jint) -> Result<()> {
    let difficulty = match difficulty {
        0 => Difficulty::Peaceful,
        1 => Difficulty::Easy,
        2 => Difficulty::Normal,
        3 => Difficulty::Hard,
        _ => return Err(illegal_arg(env, "Invalid difficulty")),
    };
    core(env, |api| api.set_difficulty(difficulty))
}

fn time<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<JLongArray<'l>> {
    let (world_age, time_of_day) = core(env, |api| api.time())?;
    long_array(
        env,
        &[
            i64::try_from(world_age).unwrap_or(i64::MAX),
            i64::try_from(time_of_day).unwrap_or(i64::MAX),
        ],
    )
}

fn set_time_of_day<'l>(env: &mut Env<'l>, _class: JClass<'l>, time_of_day: jlong) -> Result<()> {
    let value = u64::try_from(time_of_day).unwrap_or(0);
    core(env, |api| api.set_time_of_day(value))
}

/// `{clearWeatherTime, rainTime, thunderTime, raining, thundering}` (flags are 0 or 1).
fn weather<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<JIntArray<'l>> {
    let w = core(env, |api| api.weather())?;
    int_array(
        env,
        &[
            w.clear_weather_time,
            w.rain_time,
            w.thunder_time,
            i32::from(w.raining),
            i32::from(w.thundering),
        ],
    )
}

fn set_weather<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    clear_time: jint,
    rain_time: jint,
    thunder_time: jint,
    raining: jint,
    thundering: jint,
) -> Result<()> {
    core(env, |api| {
        api.set_weather_state(composter_world::persist::WeatherState {
            clear_weather_time: clear_time,
            rain_time,
            thunder_time,
            raining: raining != 0,
            thundering: thundering != 0,
        })
    })
}

fn get_block<'l>(env: &mut Env<'l>, _class: JClass<'l>, x: jint, y: jint, z: jint) -> Result<jint> {
    let state = core(env, |api| api.block(BlockPos { x, y, z }))?;
    Ok(jint::try_from(state.0).unwrap_or(0))
}

fn set_block<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jint,
    y: jint,
    z: jint,
    state: jint,
) -> Result<jboolean> {
    let Ok(state) = u32::try_from(state) else {
        return Ok(false);
    };
    core(env, |api| {
        api.set_block(BlockPos { x, y, z }, BlockState(state))
    })
}

/// The dimension with index `index` (0 overworld, 1 nether, 2 end, 3 and up the created worlds).
fn dimension_of(index: jint) -> Option<Dimension> {
    usize::try_from(index)
        .ok()
        .and_then(Dimension::from_index)
}

fn get_block_in<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    dimension: jint,
    x: jint,
    y: jint,
    z: jint,
) -> Result<jint> {
    let Some(dimension) = dimension_of(dimension) else {
        return Ok(0);
    };
    let state = core(env, |api| api.block_in(dimension, BlockPos { x, y, z }))?;
    Ok(jint::try_from(state.0).unwrap_or(0))
}

fn set_block_in<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    dimension: jint,
    x: jint,
    y: jint,
    z: jint,
    state: jint,
) -> Result<jboolean> {
    let (Some(dimension), Ok(state)) = (dimension_of(dimension), u32::try_from(state)) else {
        return Ok(false);
    };
    core(env, |api| {
        api.set_block_in(dimension, BlockPos { x, y, z }, BlockState(state))
    })
}

/// The dimension index of the player, or -1 when the player is not online.
fn player_dimension<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: JString<'l>) -> Result<jint> {
    let id = uuid(env, &id)?;
    let dimension = core(env, |api| api.player_dimension(id))?;
    Ok(dimension.map_or(-1, |d| d.index() as jint))
}

#[allow(clippy::too_many_arguments)]
fn teleport_dimension<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    dimension: jint,
    x: jdouble,
    y: jdouble,
    z: jdouble,
    yaw: jfloat,
    pitch: jfloat,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let Some(dimension) = dimension_of(dimension) else {
        return Ok(false);
    };
    core(env, |api| {
        api.teleport_dimension(id, dimension, Position { x, y, z }, Rotation { yaw, pitch })
    })
}

fn highest_block_y<'l>(env: &mut Env<'l>, _class: JClass<'l>, x: jint, z: jint) -> Result<jint> {
    let y = core(env, |api| api.highest_block_y(x, z))?;
    Ok(y.unwrap_or(jint::MIN))
}

/// Makes the dimension the active one and returns the previous index (-1: not possible).
fn enter_dimension<'l>(env: &mut Env<'l>, _class: JClass<'l>, dimension: jint) -> Result<jint> {
    let Some(dimension) = dimension_of(dimension) else {
        return Ok(-1);
    };
    let previous = core(env, |api| api.enter_dimension(dimension))?;
    Ok(previous.map_or(-1, |d| d.index() as jint))
}

/// `{dimension, x, y, z, forced}` of the respawn point, empty when there is none.
fn respawn_point<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
) -> Result<JDoubleArray<'l>> {
    let id = uuid(env, &id)?;
    let point = core(env, |api| api.respawn_point(id))?;
    match point {
        Some((dimension, pos, forced)) => double_array(
            env,
            &[
                dimension.index() as f64,
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(u8::from(forced)),
            ],
        ),
        None => double_array(env, &[]),
    }
}

#[allow(clippy::too_many_arguments)]
fn set_respawn_point<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    dimension: jint,
    x: jint,
    y: jint,
    z: jint,
    forced: jboolean,
    clear: jboolean,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let point = if clear {
        None
    } else {
        let Some(dimension) = dimension_of(dimension) else {
            return Ok(false);
        };
        Some((dimension, BlockPos { x, y, z }))
    };
    core(env, |api| api.set_respawn_point(id, point, forced))
}

/// `{centre x, centre z, size, lerp target, lerp ticks, damage per block, damage buffer,
/// warning blocks, warning ticks}`.
fn world_border<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    dimension: jint,
) -> Result<JDoubleArray<'l>> {
    let Some(dimension) = dimension_of(dimension) else {
        return double_array(env, &[]);
    };
    let b = core(env, |api| api.world_border(dimension))?;
    double_array(
        env,
        &[
            b.center_x,
            b.center_z,
            b.size,
            b.lerp_target,
            b.lerp_ticks as f64,
            b.damage_per_block,
            b.damage_buffer,
            f64::from(b.warning_blocks),
            f64::from(b.warning_ticks),
        ],
    )
}

/// `what`: 0 size (`a` = size, `b` = ticks), 1 centre (`a` = x, `b` = z), 2 damage (`a` per
/// block, `b` buffer), 3 warning (`a` blocks, `b` ticks).
fn set_world_border<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    dimension: jint,
    what: jint,
    a: jdouble,
    b: jdouble,
) -> Result<jboolean> {
    let Some(dimension) = dimension_of(dimension) else {
        return Ok(false);
    };
    core(env, |api| match what {
        0 => api.set_world_border_size(dimension, a, b as i64),
        1 => api.set_world_border_center(dimension, a, b),
        2 => api.set_world_border_damage(dimension, a, b),
        3 => {
            let blocks = a.clamp(0.0, f64::from(i32::MAX)) as i32;
            let ticks = b.clamp(0.0, f64::from(i32::MAX)) as i32;
            api.set_world_border_warning(dimension, blocks, ticks)
        }
        _ => false,
    })
}

#[allow(clippy::too_many_arguments)]
fn play_sound<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jdouble,
    y: jdouble,
    z: jdouble,
    sound: JString<'l>,
    volume: jfloat,
    pitch: jfloat,
    source: jint,
    seed: jlong,
) -> Result<()> {
    let sound = text(env, &sound)?;
    core(env, |api| {
        api.play_sound_with_options(
            None, Position { x, y, z }, &sound, volume, pitch, SoundOptions { source, seed },
        );
    })
}

// ================================================================== generic extension calls

fn parse_f64(s: &str) -> f64 {
    s.parse().unwrap_or(0.0)
}

fn parse_i32(s: &str) -> i32 {
    s.parse().unwrap_or(0)
}

fn opt_player(s: &str) -> Option<Uuid> {
    Uuid::parse_str(s).ok()
}

fn entity_ref(player: &str, id: &str) -> Option<composter_core::extension::EntityRef> {
    match opt_player(player) {
        Some(u) => Some(composter_core::extension::EntityRef::Player(u)),
        None => id.parse().ok().map(composter_core::extension::EntityRef::Entity),
    }
}

/// A block position from three decimal arguments, `None` outside the world's height.
fn view_block(x: &str, y: &str, z: &str) -> Option<BlockPos> {
    let y = parse_i32(y);
    (composter_world::WORLD_MIN_Y..composter_world::WORLD_MIN_Y + composter_world::WORLD_HEIGHT)
        .contains(&y)
        .then(|| BlockPos::new(parse_i32(x), y, parse_i32(z)))
}

fn world_entity_line(e: &composter_core::extension::WorldEntity) -> String {
    let (w, h) = composter_data::entities::id(&e.type_name)
        .and_then(|k| {
            Some((
                composter_data::entities::width(k)?,
                composter_data::entities::height(k)?,
            ))
        })
        .unwrap_or((0.25, 0.25));
    let (hp, max) = e.health.unwrap_or((-1.0, -1.0));
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        e.entity_id,
        e.uuid,
        e.type_name,
        e.position.x,
        e.position.y,
        e.position.z,
        e.velocity.x,
        e.velocity.y,
        e.velocity.z,
        hp,
        max,
        e.age,
        w,
        h
    )
}

/// One operation of the extension surface that is not worth a native of its own. `args` and the
/// result are strings; `null` is the failure (or "no such entity") answer, an empty array the
/// plain success.
fn ext_call_impl(api: &mut dyn CoreApi, op: &str, a: &[String]) -> Option<Vec<String>> {
    use composter_core::extension::{EffectInfo, StatusChange};
    let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
    let ok = |b: bool| b.then(Vec::new);
    match op {
        "status" => {
            let s = api.player_status(opt_player(arg(0))?)?;
            Some(vec![
                s.fire_ticks.to_string(),
                s.fall_distance.to_string(),
                s.air.to_string(),
                s.exhaustion.to_string(),
                s.absorption.to_string(),
                s.max_health.to_string(),
                s.invulnerable_ticks.to_string(),
            ])
        }
        "set_status" => {
            let player = opt_player(arg(0))?;
            let value = parse_f64(arg(2));
            let change = match arg(1) {
                "fire" => StatusChange::FireTicks(value as i32),
                "fall" => StatusChange::FallDistance(value),
                "air" => StatusChange::Air(value as i32),
                "exhaustion" => StatusChange::Exhaustion(value as f32),
                "absorption" => StatusChange::Absorption(value as f32),
                "sneak" => StatusChange::Sneaking(value != 0.0),
                "sprint" => StatusChange::Sprinting(value != 0.0),
                _ => return None,
            };
            ok(api.set_player_status(player, change))
        }
        "effects" => {
            let list = api.effects(entity_ref(arg(0), arg(1))?)?;
            Some(
                list.into_iter()
                    .map(|e| {
                        format!(
                            "{},{},{},{},{},{}",
                            e.effect,
                            e.amplifier,
                            e.duration,
                            u8::from(e.ambient),
                            u8::from(e.particles),
                            u8::from(e.icon)
                        )
                    })
                    .collect(),
            )
        }
        "add_effect" => {
            let entity = entity_ref(arg(0), arg(1))?;
            let flags = parse_i32(arg(5));
            ok(api.add_effect(
                entity,
                EffectInfo {
                    effect: parse_i32(arg(2)).clamp(0, 255) as u8,
                    amplifier: parse_i32(arg(3)).clamp(0, 255) as u8,
                    duration: parse_i32(arg(4)),
                    ambient: flags & 1 != 0,
                    particles: flags & 2 != 0,
                    icon: flags & 4 != 0,
                },
            ))
        }
        "remove_effect" => {
            let entity = entity_ref(arg(0), arg(1))?;
            ok(api.remove_effect(entity, parse_i32(arg(2)).clamp(0, 255) as u8))
        }
        "block_change" => {
            let player = opt_player(arg(0))?;
            let pos = BlockPos::new(parse_i32(arg(1)), parse_i32(arg(2)), parse_i32(arg(3)));
            ok(api.send_block_change(player, pos, BlockState(parse_i32(arg(4)).max(0) as u32)))
        }
        "chunks" => Some(
            api.loaded_chunks()
                .into_iter()
                .map(|(x, z)| format!("{x},{z}"))
                .collect(),
        ),
        "entities" => Some(api.world_entities().iter().map(world_entity_line).collect()),
        "entity" => {
            let id = parse_i32(arg(0));
            let e = api
                .world_entities()
                .into_iter()
                .find(|e| e.entity_id == id)?;
            Some(vec![world_entity_line(&e)])
        }
        "spawn_mob" => {
            let id = api.spawn_mob(
                arg(0),
                Position {
                    x: parse_f64(arg(1)),
                    y: parse_f64(arg(2)),
                    z: parse_f64(arg(3)),
                },
            )?;
            Some(vec![id.to_string()])
        }
        "mob_attribute" => api
            .mob_attribute(parse_i32(arg(0)), arg(1))
            .map(|v| vec![v.to_string()]),
        "set_mob_attribute" => ok(api.set_mob_attribute(
            parse_i32(arg(0)),
            arg(1),
            parse_f64(arg(2)),
        )),
        "hunger_rates" => api
            .player_hunger_rates(opt_player(arg(0))?)
            .map(|r| r.iter().map(u32::to_string).collect()),
        "set_hunger_rate" => ok(api.set_player_hunger_rate(
            opt_player(arg(0))?,
            parse_i32(arg(1)).clamp(0, 255) as u8,
            parse_i32(arg(2)).max(0) as u32,
        )),
        "place_feature" => ok(api.place_feature(
            BlockPos {
                x: parse_i32(arg(0)),
                y: parse_i32(arg(1)),
                z: parse_i32(arg(2)),
            },
            arg(3),
            arg(4).parse().unwrap_or(0),
        )),
        "player_statistic" => api
            .player_statistic(opt_player(arg(0))?, arg(1), arg(2))
            .map(|v| vec![v.to_string()]),
        "set_player_statistic" => ok(api.set_player_statistic(
            opt_player(arg(0))?,
            arg(1),
            arg(2),
            parse_i32(arg(3)),
        )),
        "player_attribute" => api
            .player_attribute(opt_player(arg(0))?, arg(1))
            .map(|v| vec![v.to_string()]),
        "player_attribute_base" => api
            .player_attribute_base(opt_player(arg(0))?, arg(1))
            .map(|v| vec![v.to_string()]),
        "set_player_attribute_base" => ok(api.set_player_attribute_base(
            opt_player(arg(0))?,
            arg(1),
            parse_f64(arg(2)),
        )),
        "player_attribute_modifiers" => Some(
            api.player_attribute_modifiers(opt_player(arg(0))?, arg(1))
                .into_iter()
                .flat_map(|(id, amount, op)| [id, amount.to_string(), op.to_string()])
                .collect(),
        ),
        "add_player_attribute_modifier" => ok(api.add_player_attribute_modifier(
            opt_player(arg(0))?,
            arg(1),
            arg(2),
            parse_f64(arg(3)),
            parse_i32(arg(4)).clamp(0, 255) as u8,
        )),
        "remove_player_attribute_modifier" => {
            ok(api.remove_player_attribute_modifier(opt_player(arg(0))?, arg(1), arg(2)))
        }
        "set_biome" => ok(api.set_biome(
            BlockPos {
                x: parse_i32(arg(0)),
                y: parse_i32(arg(1)),
                z: parse_i32(arg(2)),
            },
            arg(3),
        )),
        "spawn_falling_block" => api
            .spawn_falling_block(
                Position {
                    x: parse_f64(arg(0)),
                    y: parse_f64(arg(1)),
                    z: parse_f64(arg(2)),
                },
                BlockState(parse_i32(arg(3)).max(0) as u32),
            )
            .map(|id| vec![id.to_string()]),
        "spawn_arrow" => api
            .spawn_arrow(
                Position {
                    x: parse_f64(arg(0)),
                    y: parse_f64(arg(1)),
                    z: parse_f64(arg(2)),
                },
                [parse_f64(arg(3)), parse_f64(arg(4)), parse_f64(arg(5))],
                parse_f64(arg(6)) as f32,
                parse_f64(arg(7)) as f32,
                arg(8) == "1",
            )
            .map(|id| vec![id.to_string()]),
        "vehicle" => api
            .vehicle_of(parse_i32(arg(0)))
            .map(|v| vec![v.to_string()]),
        "riders" => Some(
            api.riders_of(parse_i32(arg(0)))
                .into_iter()
                .map(|r| r.to_string())
                .collect(),
        ),
        "mount" => ok(api.mount_entity(parse_i32(arg(0)), parse_i32(arg(1)))),
        "dismount" => ok(api.dismount_entity(parse_i32(arg(0)))),
        "rules" => Some(
            api.game_rules()
                .into_iter()
                .map(|(name, value, is_bool, default)| {
                    format!("{name}	{value}	{}	{default}", u8::from(is_bool))
                })
                .collect(),
        ),
        "set_rule" => ok(api.set_game_rule(arg(0), arg(1))),
        "transfer" => {
            let port = u16::try_from(parse_i32(arg(2))).ok().filter(|p| *p != 0)?;
            if arg(1).is_empty() {
                return None;
            }
            ok(api.send_view(
                opt_player(arg(0))?,
                ViewUpdate::Transfer {
                    host: arg(1).to_owned(),
                    port,
                },
            ))
        }
        "bossbar" => {
            // player, bar id, operation, then the operation's arguments.
            let player = opt_player(arg(0))?;
            let id = Uuid::parse_str(arg(1)).ok()?;
            let color = |s: &str| match parse_i32(s) {
                0 => BossBarColor::Pink,
                1 => BossBarColor::Blue,
                2 => BossBarColor::Red,
                3 => BossBarColor::Green,
                4 => BossBarColor::Yellow,
                5 => BossBarColor::Purple,
                _ => BossBarColor::White,
            };
            let overlay = |s: &str| match parse_i32(s) {
                1 => BossBarOverlay::Notched6,
                2 => BossBarOverlay::Notched10,
                3 => BossBarOverlay::Notched12,
                4 => BossBarOverlay::Notched20,
                _ => BossBarOverlay::Progress,
            };
            let update = match arg(2) {
                // name, progress, color, style, flags (1 darken, 2 music, 4 fog)
                "add" => {
                    let flags = parse_i32(arg(7));
                    BossBarUpdate::Add {
                        name: arg(3).to_owned(),
                        progress: (parse_f64(arg(4)) as f32).clamp(0.0, 1.0),
                        color: color(arg(5)),
                        overlay: overlay(arg(6)),
                        darken_screen: flags & 1 != 0,
                        play_music: flags & 2 != 0,
                        create_fog: flags & 4 != 0,
                    }
                }
                "remove" => BossBarUpdate::Remove,
                "progress" => BossBarUpdate::Progress((parse_f64(arg(3)) as f32).clamp(0.0, 1.0)),
                "name" => BossBarUpdate::Name(arg(3).to_owned()),
                _ => return None,
            };
            ok(api.send_view(
                player,
                ViewUpdate::BossBar {
                    id,
                    entity_id: 0,
                    update,
                },
            ))
        }
        "stop_sound" => {
            // player, sound category (empty: any), sound key (empty: any)
            let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
            ok(api.send_view(
                opt_player(arg(0))?,
                ViewUpdate::StopSound {
                    source: some(arg(1)),
                    sound: some(arg(2)),
                },
            ))
        }
        "open_sign" => {
            let pos = view_block(arg(1), arg(2), arg(3))?;
            ok(api.send_view(
                opt_player(arg(0))?,
                ViewUpdate::OpenSignEditor {
                    pos,
                    front: arg(4) != "0",
                },
            ))
        }
        "block_damage" => {
            // stage 0..=9, or -1 to clear the overlay
            let pos = view_block(arg(1), arg(2), arg(3))?;
            let stage = u8::try_from(parse_i32(arg(4))).ok().filter(|s| *s <= 9);
            ok(api.send_view(
                opt_player(arg(0))?,
                ViewUpdate::BlockBreakProgress {
                    breaker: parse_i32(arg(5)),
                    pos,
                    stage,
                },
            ))
        }
        "open_book" => ok(api.send_view(
            opt_player(arg(0))?,
            ViewUpdate::OpenBook {
                hand: if arg(1) == "1" { Hand::Off } else { Hand::Main },
            },
        )),
        "sign_change" => {
            // player, x, y, z, dye colour id, glowing, then the four front lines
            let pos = view_block(arg(1), arg(2), arg(3))?;
            let state = api.block(pos);
            if !composter_data::blocks::name(state).is_some_and(|n| n.ends_with("_sign")) {
                return None;
            }
            let mut text = SignText {
                color: parse_i32(arg(4)).clamp(0, 15) as u8,
                glowing: arg(5) == "1",
                ..SignText::default()
            };
            for (i, line) in text.messages.iter_mut().enumerate() {
                *line = Component::plain(arg(6 + i));
            }
            let sign = Sign {
                front: text,
                ..Sign::default()
            };
            ok(api.send_view(
                opt_player(arg(0))?,
                ViewUpdate::BlockEntity {
                    pos,
                    state,
                    entity: Arc::new(BlockEntity::Sign(Box::new(sign))),
                },
            ))
        }
        "animate" => {
            // entity id, 0 swing main hand, 1 swing off hand, 2 hurt, 3 death, 4 love hearts, 5 firework
            let entity_id = parse_i32(arg(0));
            let update = match parse_i32(arg(1)) {
                0 => ViewUpdate::EntitySwing { entity_id, hand: Hand::Main },
                1 => ViewUpdate::EntitySwing { entity_id, hand: Hand::Off },
                2 => ViewUpdate::EntityStatus { entity_id, status: EntityStatus::Hurt },
                3 => ViewUpdate::EntityStatus { entity_id, status: EntityStatus::Death },
                4 => ViewUpdate::EntityStatus { entity_id, status: EntityStatus::InLove },
                5 => ViewUpdate::EntityStatus { entity_id, status: EntityStatus::FireworkExplode },
                6 => ViewUpdate::EntityStatus { entity_id, status: EntityStatus::TotemUse },
                // 100 + a Java entity event id (`EntityEffect.getData()`)
                n @ 100..=355 => ViewUpdate::EntityStatus {
                    entity_id,
                    status: EntityStatus::Event((n - 100) as u8),
                },
                _ => return None,
            };
            ok(api.broadcast_entity_view(entity_id, update))
        }
        "recipes" => api.recipe_book(opt_player(arg(0))?),
        "recipe_change" => {
            // player, unlock (1) / remove (0), recipe names...
            let names: Vec<String> = a.iter().skip(2).cloned().collect();
            api.unlock_recipes(opt_player(arg(0))?, &names, arg(1) == "1")
                .map(|n| vec![n.to_string()])
        }
        "adv_ids" => Some(api.advancement_ids()),
        "adv_info" => {
            let info = api.advancement_info(arg(0))?;
            let flag = |b: bool| if b { "1" } else { "0" }.to_owned();
            let mut out = vec![info.parent.clone().unwrap_or_default()];
            match &info.display {
                Some(d) => out.extend([
                    "1".to_owned(),
                    d.title.clone(),
                    d.description.clone(),
                    d.frame.clone(),
                    d.icon.clone(),
                    flag(d.hidden),
                    flag(d.show_toast),
                    flag(d.announce_to_chat),
                    d.x.to_string(),
                    d.y.to_string(),
                ]),
                None => out.extend(["0".to_owned(), String::new(), String::new(), String::new(), String::new(), "0".to_owned(), "0".to_owned(), "0".to_owned(), "0".to_owned(), "0".to_owned()]),
            }
            out.push(info.criteria.join(","));
            out.extend(info.requirements.iter().map(|g| g.join(",")));
            Some(out)
        }
        "adv_progress" => api
            .advancement_progress(opt_player(arg(0))?, arg(1))
            .map(|v| v.into_iter().map(|(name, when)| format!("{name}={when}")).collect()),
        "adv_change" => api
            .change_criterion(opt_player(arg(0))?, arg(1), arg(2), arg(3) == "1")
            .map(|changed| vec![if changed { "1" } else { "0" }.to_owned()]),
        "damage_mob" => ok(api.damage_mob(parse_i32(arg(0)), parse_f64(arg(1)) as f32)),
        "lightning" => {
            let id = api.strike_lightning(Position {
                x: parse_f64(arg(0)),
                y: parse_f64(arg(1)),
                z: parse_f64(arg(2)),
            })?;
            Some(vec![id.to_string()])
        }
        "explode" => ok(api.create_explosion(
            Position {
                x: parse_f64(arg(0)),
                y: parse_f64(arg(1)),
                z: parse_f64(arg(2)),
            },
            parse_f64(arg(3)) as f32,
            arg(4) == "1",
            arg(5) == "1",
        )),
        _ => api.ext_op(op, a),
    }
}

fn ext_call_items<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    op: JString<'l>,
    args: JObjectArray<'l, JString<'l>>,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<JObjectArray<'l, JString<'l>>> {
    let op = text(env, &op)?;
    let args = read_string_array(env, &args)?;
    let int_values = read_int_array(env, &ints)?;
    let str_values = read_string_array(env, &strs)?;
    let items = match crate::codec::decode_stacks(&int_values, &str_values) {
        Ok(items) => items,
        Err(StackDecodeError::InvalidValue) => return Ok(JObjectArray::<JString>::null()),
        Err(StackDecodeError::Malformed(msg)) => return Err(illegal_arg(env, msg)),
    };
    let result = core(env, |api| api.ext_op_items(&op, &args, items))?;
    match result {
        Some(lines) => string_array_from_owned(env, &lines),
        None => Ok(JObjectArray::<JString>::null()),
    }
}

/// `CoreApi::ext_op_stacks`: `Object[3] { int[] ints, String[] strs, String[] lines }`, the answer's stacks packed
/// as usual, then its lines; null for a failure.
fn ext_call_stacks<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    op: JString<'l>,
    args: JObjectArray<'l, JString<'l>>,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<JObjectArray<'l, JObject<'l>>> {
    let op = text(env, &op)?;
    let args = read_string_array(env, &args)?;
    let int_values = read_int_array(env, &ints)?;
    let str_values = read_string_array(env, &strs)?;
    let items = match crate::codec::decode_stacks(&int_values, &str_values) {
        Ok(items) => items,
        Err(StackDecodeError::InvalidValue) => return Ok(JObjectArray::<JObject>::null()),
        Err(StackDecodeError::Malformed(msg)) => return Err(illegal_arg(env, msg)),
    };
    let result = core(env, |api| api.ext_op_stacks(&op, &args, items))?;
    let Some((lines, stacks)) = result else {
        return Ok(JObjectArray::<JObject>::null());
    };
    let packed = encode_stacks(&stacks);
    let ints = int_array(env, &packed.ints)?;
    let strs = string_array_from_owned(env, &packed.strs)?;
    let lines = string_array_from_owned(env, &lines)?;
    let out = JObjectArray::<JObject>::new(env, 3, JObject::null())?;
    out.set_element(env, 0, &ints)?;
    out.set_element(env, 1, &strs)?;
    out.set_element(env, 2, &lines)?;
    Ok(out)
}

fn ext_call<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    op: JString<'l>,
    args: JObjectArray<'l, JString<'l>>,
) -> Result<JObjectArray<'l, JString<'l>>> {
    let op = text(env, &op)?;
    let args = read_string_array(env, &args)?;
    let result = core(env, |api| ext_call_impl(api, &op, &args))?;
    match result {
        Some(lines) => string_array_from_owned(env, &lines),
        None => Ok(JObjectArray::<JString>::null()),
    }
}
// ================================================================== entities

fn entity_ids<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<JIntArray<'l>> {
    let ids: Vec<i32> = core(env, |api| {
        api.entities().iter().map(|e| e.entity_id).collect()
    })?;
    int_array(env, &ids)
}

fn entity_state<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    entity_id: jint,
) -> Result<JDoubleArray<'l>> {
    let snapshot = core(env, |api| api.entity(entity_id))?;
    match snapshot {
        Some(e) => double_array(env, &entity_state_array(&e)),
        None => Ok(JDoubleArray::null()),
    }
}

fn entity_uuid<'l>(env: &mut Env<'l>, _class: JClass<'l>, entity_id: jint) -> Result<JString<'l>> {
    let id = core(env, |api| api.entity(entity_id).map(|e| e.uuid.to_string()))?;
    match id {
        Some(id) => JString::from_str(env, id),
        None => Ok(JString::null()),
    }
}

fn entity_stack<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    entity_id: jint,
) -> Result<JObjectArray<'l, JObject<'l>>> {
    let stack = core(env, |api| {
        api.entity(entity_id).and_then(|e| match e.kind {
            EntityKind::Item { stack } => Some(stack),
            EntityKind::Player
            | EntityKind::Projectile { .. }
            | EntityKind::Mob(_)
            | EntityKind::PrimedTnt { .. }
            | EntityKind::FallingBlock { .. }
            | EntityKind::Lightning
            | EntityKind::AreaEffectCloud { .. }
            | EntityKind::EndCrystal { .. }
            | EntityKind::Vehicle(_)
            | EntityKind::Hanging(_)
            | EntityKind::Special(_)
            | EntityKind::ExperienceOrb { .. } => None,
        })
    })?;
    match stack {
        Some(s) => packed_to_object_array(env, &encode_stack(Some(&s))),
        None => Ok(JObjectArray::<JObject>::null()),
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_item<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jdouble,
    y: jdouble,
    z: jdouble,
    vx: jdouble,
    vy: jdouble,
    vz: jdouble,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<jint> {
    let Some(Some(stack)) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Ok(-1);
    };
    let id = core(env, |api| {
        api.spawn_item(
            Position { x, y, z },
            stack,
            Velocity {
                x: vx,
                y: vy,
                z: vz,
            },
        )
    })?;
    Ok(id.unwrap_or(-1))
}

fn remove_entity<'l>(env: &mut Env<'l>, _class: JClass<'l>, entity_id: jint) -> Result<jboolean> {
    core(env, |api| api.remove_entity(entity_id))
}

fn teleport_entity<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    entity_id: jint,
    x: jdouble,
    y: jdouble,
    z: jdouble,
) -> Result<jboolean> {
    core(env, |api| {
        api.teleport_entity(entity_id, Position { x, y, z })
    })
}

fn set_entity_velocity<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    entity_id: jint,
    vx: jdouble,
    vy: jdouble,
    vz: jdouble,
) -> Result<jboolean> {
    core(env, |api| {
        api.set_entity_velocity(
            entity_id,
            Velocity {
                x: vx,
                y: vy,
                z: vz,
            },
        )
    })
}

fn set_entity_item<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    entity_id: jint,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<jboolean> {
    let Some(Some(stack)) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Ok(false);
    };
    core(env, |api| api.set_entity_item(entity_id, stack))
}

// ================================================================== items, blocks, settings

fn item_state<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    entity_id: jint,
) -> Result<JLongArray<'l>> {
    match core(env, |api| api.item_state(entity_id))? {
        Some(st) => long_array(
            env,
            &[
                i64::from(st.pickup_delay),
                i64::from(st.ticks),
                i64::from(st.age),
                i64::from(st.unlimited_lifetime),
                i64::from(st.gravity),
                i64::from(st.on_ground),
            ],
        ),
        None => Ok(JLongArray::null()),
    }
}

/// `which`: 0 = owner, 1 = thrower.
fn item_actor<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    entity_id: jint,
    which: jint,
) -> Result<JString<'l>> {
    let id = core(env, |api| {
        api.item_state(entity_id)
            .and_then(|st| if which == 0 { st.owner } else { st.thrower })
    })?;
    match id {
        Some(id) => JString::from_str(env, id.to_string()),
        None => Ok(JString::null()),
    }
}

#[allow(clippy::too_many_arguments)]
fn set_item_state<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    entity_id: jint,
    pickup_delay: jlong,
    ticks: jlong,
    age: jlong,
    unlimited: jboolean,
    gravity: jboolean,
    owner: JString<'l>,
    thrower: JString<'l>,
) -> Result<jboolean> {
    let owner = match opt_text(env, &owner)? {
        Some(s) => Some(uuid_of(env, &s)?),
        None => None,
    };
    let thrower = match opt_text(env, &thrower)? {
        Some(s) => Some(uuid_of(env, &s)?),
        None => None,
    };
    let clamp = |v: jlong| u32::try_from(v.clamp(0, i64::from(u32::MAX))).unwrap_or(0);
    let state = ItemState {
        pickup_delay: clamp(pickup_delay),
        ticks: clamp(ticks),
        age: clamp(age),
        unlimited_lifetime: unlimited,
        gravity,
        owner,
        thrower,
        on_ground: false,
    };
    core(env, |api| api.set_item_state(entity_id, state))
}

fn uuid_of(env: &mut Env<'_>, raw: &str) -> Result<Uuid> {
    match Uuid::parse_str(raw) {
        Ok(id) => Ok(id),
        Err(_) => Err(illegal_arg(env, &format!("not a UUID: {raw}"))),
    }
}

/// `(block light << 4) | sky light`.
fn light_at<'l>(env: &mut Env<'l>, _class: JClass<'l>, x: jint, y: jint, z: jint) -> Result<jint> {
    let (block, sky) = core(env, |api| api.light_at(BlockPos { x, y, z }))?;
    Ok((jint::from(block) << 4) | jint::from(sky))
}

fn biome_at<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jint,
    y: jint,
    z: jint,
) -> Result<JString<'l>> {
    match core(env, |api| api.biome_at(BlockPos { x, y, z }))? {
        Some(name) => JString::from_str(env, name),
        None => Ok(JString::null()),
    }
}

/// `face`: 0 down, 1 up, 2 north, 3 south, 4 west, 5 east.
fn power_from<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jint,
    y: jint,
    z: jint,
    face: jint,
) -> Result<jint> {
    let Some(face) = decode_face(face) else {
        return Err(illegal_arg(env, "face must be 0..=5"));
    };
    let power = core(env, |api| api.power_from(BlockPos { x, y, z }, face))?;
    Ok(jint::from(power))
}

fn decode_face(face: jint) -> Option<Face> {
    Some(match face {
        0 => Face::Down,
        1 => Face::Up,
        2 => Face::North,
        3 => Face::South,
        4 => Face::West,
        5 => Face::East,
        _ => return None,
    })
}

fn block_drops<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jint,
    y: jint,
    z: jint,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<JObjectArray<'l, JObject<'l>>> {
    let Some(tool) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Err(illegal_arg(env, "invalid tool stack"));
    };
    let drops = core(env, |api| {
        api.block_drops(BlockPos { x, y, z }, tool.as_ref())
    })?;
    let stacks: Vec<Option<ItemStack>> = drops.into_iter().map(Some).collect();
    packed_to_object_array(env, &encode_stacks(&stacks))
}

#[allow(clippy::too_many_arguments)]
fn break_naturally<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jint,
    y: jint,
    z: jint,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
    drop_loot: jboolean,
) -> Result<jboolean> {
    let Some(tool) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Err(illegal_arg(env, "invalid tool stack"));
    };
    core(env, |api| {
        api.break_block_naturally(BlockPos { x, y, z }, tool.as_ref(), drop_loot)
    })
}

fn set_default_game_mode<'l>(env: &mut Env<'l>, _class: JClass<'l>, mode: jint) -> Result<()> {
    let Some(mode) = decode_game_mode(mode) else {
        return Err(illegal_arg(env, "Invalid game mode"));
    };
    core(env, |api| api.set_default_game_mode(mode))
}

/// `{maxViewDistance, simulationDistance, defaultGameMode}`.
fn server_settings<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<JIntArray<'l>> {
    let st = core(env, |api| api.server_settings())?;
    let mode = match st.default_game_mode {
        GameMode::Survival => 0,
        GameMode::Creative => 1,
        GameMode::Adventure => 2,
        GameMode::Spectator => 3,
    };
    int_array(
        env,
        &[
            i32::from(st.max_view_distance),
            i32::from(st.simulation_distance),
            mode,
        ],
    )
}

/// Static block state data: `{hardness, blastResistance, lightEmission, lightOpacity, flags,
/// pushReaction, boxCount, (minX, minY, minZ, maxX, maxY, maxZ) * boxCount}`.
/// flags: bit0 solid, bit1 full cube, bit2 redstone conductor, bit3 replaceable, bit4 signal source,
/// bit5 needs the right tool for drops. pushReaction: 0 normal, 1 push only, 2 destroy, 3 block, 4 ignore.
fn block_props<'l>(env: &mut Env<'l>, _class: JClass<'l>, state: jint) -> Result<JDoubleArray<'l>> {
    use composter_data::blocks as b;
    let Ok(raw) = u32::try_from(state) else {
        return Ok(JDoubleArray::null());
    };
    let st = BlockState(raw);
    if raw >= b::STATE_COUNT {
        return Ok(JDoubleArray::null());
    }
    let mut flags = 0.0;
    for (bit, on) in [
        b::is_solid(st),
        b::is_solid_full_cube(st),
        b::is_redstone_conductor(st),
        b::is_replaceable(st),
        b::is_signal_source(st),
        b::requires_correct_tool(st),
    ]
    .into_iter()
    .enumerate()
    {
        if on {
            flags += f64::from(1u32 << bit);
        }
    }
    let push = match b::push_reaction(st) {
        b::PushReaction::PushPull => 0.0,
        b::PushReaction::PushOnly => 1.0,
        b::PushReaction::Popped => 2.0,
        b::PushReaction::Immovable => 3.0,
        b::PushReaction::IgnoreEntity => 4.0,
    };
    let boxes = b::collision_boxes(st);
    let mut out = vec![
        f64::from(b::destroy_time(st)),
        f64::from(b::explosion_resistance(st)),
        f64::from(b::light_emission(st)),
        f64::from(b::light_opacity(st)),
        flags,
        push,
        boxes.len() as f64,
    ];
    for bx in boxes {
        out.extend([bx.min_x, bx.min_y, bx.min_z, bx.max_x, bx.max_y, bx.max_z]);
    }
    double_array(env, &out)
}

/// Crafting recipes, flat: `[count, per recipe: kind (0 shaped, 1 shapeless), width, height, resultItem,
/// resultCount, cellCount, per cell: n (0 = must be empty) followed by n item ids]`. The names come from
/// `recipe_names` in the same order.
fn recipe_data<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<JIntArray<'l>> {
    use composter_data::recipes as r;
    let all = r::all();
    let mut out = vec![i32::try_from(all.len()).unwrap_or(i32::MAX)];
    for recipe in all {
        out.push(match recipe.kind {
            r::RecipeKind::Shaped => 0,
            r::RecipeKind::Shapeless => 1,
        });
        out.push(i32::from(recipe.width));
        out.push(i32::from(recipe.height));
        out.push(i32::try_from(recipe.result_item).unwrap_or(0));
        out.push(i32::from(recipe.result_count));
        out.push(i32::try_from(recipe.ingredients.len()).unwrap_or(0));
        for cell in &recipe.ingredients {
            match cell {
                None => out.push(0),
                Some(set) => {
                    out.push(i32::try_from(set.len()).unwrap_or(0));
                    out.extend(set.iter().map(|id| i32::from(*id)));
                }
            }
        }
    }
    int_array(env, &out)
}

fn recipe_names<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
) -> Result<JObjectArray<'l, JString<'l>>> {
    let names: Vec<&str> = composter_data::recipes::all().iter().map(|r| r.name).collect();
    let refs: Vec<Option<&str>> = names.into_iter().map(Some).collect();
    string_array(env, &refs)
}

/// Cooking recipes, flat: `[count, per recipe: kind (0 smelting, 1 blasting, 2 smoking, 3 campfire),
/// resultItem, resultCount, cookingTime, experienceBits, ingredientCount, ingredient ids]`.
fn cooking_data<'l>(env: &mut Env<'l>, _class: JClass<'l>) -> Result<JIntArray<'l>> {
    use composter_data::recipes as r;
    let all = r::cooking_recipes();
    let mut out = vec![i32::try_from(all.len()).unwrap_or(i32::MAX)];
    for recipe in all {
        out.push(match recipe.kind {
            r::CookingKind::Smelting => 0,
            r::CookingKind::Blasting => 1,
            r::CookingKind::Smoking => 2,
            r::CookingKind::Campfire => 3,
        });
        out.push(i32::try_from(recipe.result_item).unwrap_or(0));
        out.push(i32::from(recipe.result_count));
        out.push(i32::from(recipe.cooking_time));
        out.push(i32::from_ne_bytes(
            recipe.experience.to_bits().to_ne_bytes(),
        ));
        out.push(i32::try_from(recipe.ingredient.len()).unwrap_or(0));
        out.extend(recipe.ingredient.iter().map(|id| i32::from(*id)));
    }
    int_array(env, &out)
}

fn cooking_names<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
) -> Result<JObjectArray<'l, JString<'l>>> {
    let refs: Vec<Option<&str>> = composter_data::recipes::cooking_recipes()
        .iter()
        .map(|r| Some(r.name))
        .collect();
    string_array(env, &refs)
}

/// Whether `item` is the right tool for the drops of the block state.
fn is_preferred_tool<'l>(
    _env: &mut Env<'l>,
    _class: JClass<'l>,
    state: jint,
    item: jint,
) -> Result<jboolean> {
    let (Ok(state), Ok(item)) = (u32::try_from(state), u32::try_from(item)) else {
        return Ok(false);
    };
    Ok(composter_data::mining::correct_tool_for_drops(
        BlockState(state),
        Some(item),
    ))
}

/// Names (with namespace) of all tags of a registry (0 blocks, 1 items).
fn tag_names<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    registry: jint,
) -> Result<JObjectArray<'l, JString<'l>>> {
    let names: Vec<&str> = match registry {
        0 => composter_data::tags::block_tag_names().collect(),
        1 => composter_data::tags::item_tag_names().collect(),
        _ => Vec::new(),
    };
    let refs: Vec<Option<&str>> = names.into_iter().map(Some).collect();
    string_array(env, &refs)
}

/// Registry names (with namespace) of the members of a tag; null for an unknown tag.
fn tag_members<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    registry: jint,
    name: JString<'l>,
) -> Result<JObjectArray<'l, JString<'l>>> {
    let name = text(env, &name)?;
    let members: Option<Vec<&str>> = match registry {
        0 => composter_data::tags::block_tag(&name).map(|ids| {
            ids.iter()
                .filter_map(|id| composter_data::blocks::block_name(*id))
                .collect()
        }),
        1 => composter_data::tags::item_tag(&name).map(|ids| {
            ids.iter()
                .filter_map(|id| composter_data::items::name(u32::from(*id)))
                .collect()
        }),
        _ => None,
    };
    match members {
        Some(m) => {
            let refs: Vec<Option<&str>> = m.into_iter().map(Some).collect();
            string_array(env, &refs)
        }
        None => Ok(JObjectArray::<JString>::null()),
    }
}

/// The crafting recipe (index into `recipe_names`) that a grid matches, or -1. `items[i]` is the item
/// id of cell `i` (row-major) or -1 for an empty cell.
fn match_crafting<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    items: JIntArray<'l>,
    width: jint,
    height: jint,
) -> Result<jint> {
    let cells = read_int_array(env, &items)?;
    let grid: Vec<Option<u32>> = cells.iter().map(|c| u32::try_from(*c).ok()).collect();
    let (Ok(w), Ok(h)) = (usize::try_from(width), usize::try_from(height)) else {
        return Ok(-1);
    };
    Ok(composter_data::recipes::match_crafting(&grid, w, h)
        .and_then(|m| jint::try_from(m.recipe).ok())
        .unwrap_or(-1))
}

// ================================================================== players

fn send_message<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    message: JString<'l>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let message = text(env, &message)?;
    core(env, |api| api.send_message(id, &message))
}

fn broadcast_message<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    message: JString<'l>,
) -> Result<()> {
    let message = text(env, &message)?;
    core(env, |api| api.broadcast_message(&message))
}

fn send_action_bar<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    message: JString<'l>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let message = text(env, &message)?;
    core(env, |api| api.send_action_bar(id, &message))
}

#[allow(clippy::too_many_arguments)]
fn send_title<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    title: JString<'l>,
    subtitle: JString<'l>,
    fade_in: jint,
    stay: jint,
    fade_out: jint,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let title = text(env, &title)?;
    let subtitle = text(env, &subtitle)?;
    let fade_in = u32::try_from(fade_in).unwrap_or(0);
    let stay = u32::try_from(stay).unwrap_or(0);
    let fade_out = u32::try_from(fade_out).unwrap_or(0);
    core(env, |api| {
        api.send_title(id, &title, &subtitle, fade_in, stay, fade_out)
    })
}

#[allow(clippy::too_many_arguments)]
fn play_sound_to<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    x: jdouble,
    y: jdouble,
    z: jdouble,
    sound: JString<'l>,
    volume: jfloat,
    pitch: jfloat,
    source: jint,
    seed: jlong,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let sound = text(env, &sound)?;
    core(env, |api| {
        api.play_sound_with_options(
            Some(id), Position { x, y, z }, &sound, volume, pitch, SoundOptions { source, seed },
        )
    })
}

fn kick<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    reason: JString<'l>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let reason = text(env, &reason)?;
    core(env, |api| api.kick(id, &reason))
}

#[allow(clippy::too_many_arguments)]
fn teleport<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    x: jdouble,
    y: jdouble,
    z: jdouble,
    yaw: jfloat,
    pitch: jfloat,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| {
        api.teleport(id, Position { x, y, z }, Rotation { yaw, pitch })
    })
}

fn set_velocity<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    vx: jdouble,
    vy: jdouble,
    vz: jdouble,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| {
        api.set_velocity(
            id,
            Velocity {
                x: vx,
                y: vy,
                z: vz,
            },
        )
    })
}

fn set_game_mode<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    game_mode: jint,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let Some(mode) = decode_game_mode(game_mode) else {
        return Err(illegal_arg(env, &format!("invalid game mode: {game_mode}")));
    };
    core(env, |api| api.set_game_mode(id, mode))
}

fn set_health<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    health: jfloat,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| api.set_health(id, health))
}

fn damage<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    amount: jfloat,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| api.damage(id, amount))
}

fn set_food<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    food: jint,
    saturation: jfloat,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let food = food.clamp(0, i32::from(u8::MAX)) as u8;
    core(env, |api| api.set_food(id, food, saturation))
}

/// `{level, total, floatToIntBits(progress)}`, empty when the player is not online.
fn experience<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: JString<'l>) -> Result<JIntArray<'l>> {
    let id = uuid(env, &id)?;
    let state = core(env, |api| api.experience(id))?;
    match state {
        Some((level, progress, total)) => {
            int_array(env, &[level, total, progress.to_bits() as i32])
        }
        None => int_array(env, &[]),
    }
}

fn set_experience<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    level: jint,
    progress: jfloat,
    total: jint,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| api.set_experience(id, level, progress, total))
}

fn give_experience<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    amount: jint,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| api.give_experience(id, amount))
}

fn give_experience_levels<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    amount: jint,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| api.give_experience_levels(id, amount))
}

fn set_player_list_name<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    name: JString<'l>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let name = opt_text(env, &name)?;
    core(env, |api| api.set_player_list_name(id, name.as_deref()))
}

fn set_player_list_header_footer<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    header: JString<'l>,
    footer: JString<'l>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let header = text(env, &header)?;
    let footer = text(env, &footer)?;
    core(env, |api| {
        api.set_player_list_header_footer(id, &header, &footer)
    })
}

fn set_sidebar<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    title: JString<'l>,
    texts: JObjectArray<'l, JString<'l>>,
    scores: JIntArray<'l>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let title = opt_text(env, &title)?;
    let sidebar = match title {
        None => None,
        Some(title) => {
            let texts = read_string_array(env, &texts)?;
            let scores = read_int_array(env, &scores)?;
            if texts.len() != scores.len() {
                return Err(illegal_arg(
                    env,
                    "sidebar texts and scores arrays must have the same length",
                ));
            }
            Some(Sidebar {
                title,
                lines: texts.into_iter().zip(scores).collect(),
            })
        }
    };
    core(env, |api| api.set_sidebar(id, sidebar))
}

// ================================================================== inventories

fn inventory<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
) -> Result<JObjectArray<'l, JObject<'l>>> {
    let id = uuid(env, &id)?;
    let slots = core(env, |api| api.inventory(id))?;
    match slots {
        Some(slots) => packed_to_object_array(env, &encode_stacks(&slots)),
        None => Ok(JObjectArray::<JObject>::null()),
    }
}

fn slot<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    kind: jint,
    index: jint,
) -> Result<JObjectArray<'l, JObject<'l>>> {
    let id = uuid(env, &id)?;
    let Some(slot) = decode_slot(kind, index) else {
        return Ok(JObjectArray::<JObject>::null());
    };
    let read = core(env, |api| api.slot(id, slot))?;
    match read {
        Some(item) => packed_to_object_array(env, &encode_stack(item.as_ref())),
        None => Ok(JObjectArray::<JObject>::null()),
    }
}

#[allow(clippy::too_many_arguments)]
fn set_slot<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    kind: jint,
    index: jint,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let Some(slot) = decode_slot(kind, index) else {
        return Ok(false);
    };
    let Some(item) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Ok(false);
    };
    core(env, |api| api.set_slot(id, slot, item))
}

fn give_item<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<jint> {
    let id = uuid(env, &id)?;
    let Some(Some(stack)) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Ok(-1);
    };
    let remaining = core(env, |api| api.give_item(id, stack))?;
    Ok(remaining.map_or(-1, i32::from))
}

fn set_held_slot<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    slot: jint,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let Ok(slot) = u8::try_from(slot) else {
        return Ok(false);
    };
    core(env, |api| api.set_held_slot(id, slot))
}

// ================================================================== containers

fn create_container<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    rows: jint,
    title: JString<'l>,
) -> Result<jlong> {
    let title = text(env, &title)?;
    let Ok(rows) = u8::try_from(rows) else {
        return Ok(-1);
    };
    let id = core(env, |api| api.create_container(rows, &title))?;
    Ok(id.map_or(-1, |c| i64::try_from(c.0).unwrap_or(-1)))
}

fn remove_container<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    container: jlong,
) -> Result<jboolean> {
    let Some(id) = container_id(container) else {
        return Ok(false);
    };
    core(env, |api| api.remove_container(id))
}

fn block_container<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    x: jint,
    y: jint,
    z: jint,
) -> Result<jlong> {
    let id = core(env, |api| api.block_container(BlockPos { x, y, z }))?;
    Ok(id.map_or(-1, |c| i64::try_from(c.0).unwrap_or(-1)))
}

fn container_items<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    container: jlong,
) -> Result<JObjectArray<'l, JObject<'l>>> {
    let Some(id) = container_id(container) else {
        return Ok(JObjectArray::<JObject>::null());
    };
    let items = core(env, |api| api.container_items(id))?;
    match items {
        Some(items) => packed_to_object_array(env, &encode_stacks(&items)),
        None => Ok(JObjectArray::<JObject>::null()),
    }
}

fn set_container_slot<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    container: jlong,
    slot: jint,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<jboolean> {
    let Some(id) = container_id(container) else {
        return Ok(false);
    };
    let Ok(slot) = u8::try_from(slot) else {
        return Ok(false);
    };
    let Some(item) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Ok(false);
    };
    core(env, |api| api.set_container_slot(id, slot, item))
}

fn ender_items<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
) -> Result<JObjectArray<'l, JObject<'l>>> {
    let id = uuid(env, &id)?;
    match core(env, |api| api.ender_items(id))? {
        Some(items) => packed_to_object_array(env, &encode_stacks(&items)),
        None => Ok(JObjectArray::<JObject>::null()),
    }
}

fn set_ender_slot<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    slot: jint,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let Ok(slot) = u8::try_from(slot) else {
        return Ok(false);
    };
    let Some(item) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Ok(false);
    };
    core(env, |api| api.set_ender_slot(id, slot, item))
}

fn send_equipment<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    entity_id: jint,
    slot: jint,
    ints: JIntArray<'l>,
    strs: JObjectArray<'l, JString<'l>>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let slot = match slot {
        0 => EquipmentSlot::MainHand,
        1 => EquipmentSlot::OffHand,
        2 => EquipmentSlot::Feet,
        3 => EquipmentSlot::Legs,
        4 => EquipmentSlot::Chest,
        5 => EquipmentSlot::Head,
        6 => EquipmentSlot::Body,
        7 => EquipmentSlot::Saddle,
        _ => return Ok(false),
    };
    let Some(item) = decode_single_stack_jni(env, &ints, &strs)? else {
        return Ok(false);
    };
    core(env, |api| {
        api.send_view(
            id,
            ViewUpdate::EntityEquipment {
                entity_id,
                slot,
                item,
            },
        )
    })
}

fn container_viewers<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    container: jlong,
) -> Result<JObjectArray<'l, JString<'l>>> {
    let Some(id) = container_id(container) else {
        return string_array(env, &[]);
    };
    let viewers: Vec<String> = core(env, |api| {
        api.container_viewers(id)
            .into_iter()
            .map(|u| u.to_string())
            .collect()
    })?;
    string_array_from_owned(env, &viewers)
}

fn open_container<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    container: jlong,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    let Some(container) = container_id(container) else {
        return Ok(false);
    };
    core(env, |api| api.open_container(id, container))
}

fn open_crafting_table<'l>(
    env: &mut Env<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| api.open_crafting_table(id))
}

fn close_container<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: JString<'l>) -> Result<jboolean> {
    let id = uuid(env, &id)?;
    core(env, |api| api.close_container(id))
}

fn open_container_of<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: JString<'l>) -> Result<jlong> {
    let id = uuid(env, &id)?;
    let container = core(env, |api| api.open_container_of(id))?;
    Ok(container.map_or(-1, |c| i64::try_from(c.0).unwrap_or(-1)))
}

fn enchantment_offers<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: jlong) -> Result<JIntArray<'l>> {
    let Ok(id) = u64::try_from(id) else { return Ok(JIntArray::null()) };
    let Some((seed, offers)) = core(env, |api| api.enchantment_offers(ContainerId(id)))? else { return Ok(JIntArray::null()) };
    let mut values = vec![seed];
    for offer in offers { values.extend([offer.cost, offer.enchantment, offer.level]); }
    int_array(env, &values)
}

fn set_enchantment_offers<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: jlong, values: JIntArray<'l>) -> Result<jboolean> {
    let Ok(id) = u64::try_from(id) else { return Ok(false) };
    let values = read_int_array(env, &values)?;
    if values.len() != 9 { return Ok(false); }
    let offers = std::array::from_fn(|i| composter_core::session::EnchantOption {
        cost: values[i * 3], enchantment: values[i * 3 + 1], level: values[i * 3 + 2],
    });
    core(env, |api| api.set_enchantment_offers(ContainerId(id), offers))
}

fn anvil_state<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: jlong) -> Result<JIntArray<'l>> {
    let Ok(id) = u64::try_from(id) else { return Ok(JIntArray::null()) };
    let Some((_, cost, count, maximum)) = core(env, |api| api.anvil_state(ContainerId(id)))? else { return Ok(JIntArray::null()) };
    int_array(env, &[cost, i32::from(count), maximum])
}

fn anvil_rename<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: jlong) -> Result<JString<'l>> {
    let Ok(id) = u64::try_from(id) else { return Ok(JString::null()) };
    match core(env, |api| api.anvil_state(ContainerId(id)))?.and_then(|v| v.0) {
        Some(name) => JString::from_str(env, name),
        None => Ok(JString::null()),
    }
}

fn set_anvil_state<'l>(env: &mut Env<'l>, _class: JClass<'l>, id: jlong, values: JIntArray<'l>) -> Result<jboolean> {
    let Ok(id) = u64::try_from(id) else { return Ok(false) };
    let values = read_int_array(env, &values)?;
    if values.len() != 3 { return Ok(false); }
    core(env, |api| api.set_anvil_state(ContainerId(id), values[0], values[1].clamp(0, 255) as u8, values[2]))
}

/// Every native of `dev.composter.bridge.Natives`.
// The `native_method!` expansion calls a std API that was renamed; not ours to fix.
#[allow(deprecated)]
pub(crate) const NATIVES: &[NativeMethod<'static>] = &[
    // server
    native_method! { static fn online_player_ids() -> java.lang.String[] },
    native_method! { static fn player_name(id: JString) -> JString },
    native_method! { static fn player_state(id: JString) -> jdouble[] },
    native_method! { static fn max_players() -> jint },
    native_method! { static fn current_tick() -> jlong },
    native_method! { static fn request_shutdown() },
    native_method! { static fn save_all() },
    native_method! { static fn console_message(message: JString) },
    native_method! { static fn set_commands(names: java.lang.String[], descriptions: java.lang.String[]) },
    native_method! { static fn set_command_permissions(id: JString, labels: java.lang.String[]) },
    native_method! { static fn is_op(id: JString) -> jboolean },
    native_method! { static fn set_op(id: JString, name: JString, op: jboolean) },
    native_method! { static fn jvm_exiting() },
    native_method! { static fn log(level: jint, message: JString) },
    // world
    native_method! { static fn world_name() -> JString },
    native_method! { static fn world_seed() -> jlong },
    native_method! { static fn world_spawn() -> jdouble[] },
    native_method! { static fn set_world_spawn(x: jdouble, y: jdouble, z: jdouble, yaw: jfloat, pitch: jfloat) -> jboolean },
    native_method! { static fn difficulty() -> jint },
    native_method! { static fn set_difficulty(difficulty: jint) },
    native_method! { static fn time() -> jlong[] },
    native_method! { static fn set_time_of_day(time_of_day: jlong) },
    native_method! { static fn weather() -> jint[] },
    native_method! { static fn set_weather(clear_time: jint, rain_time: jint, thunder_time: jint, raining: jint, thundering: jint) },
    native_method! { static fn get_block(x: jint, y: jint, z: jint) -> jint },
    native_method! { static fn set_block(x: jint, y: jint, z: jint, state: jint) -> jboolean },
    native_method! { static fn get_block_in(dimension: jint, x: jint, y: jint, z: jint) -> jint },
    native_method! { static fn set_block_in(dimension: jint, x: jint, y: jint, z: jint, state: jint) -> jboolean },
    native_method! { static fn player_dimension(id: JString) -> jint },
    native_method! {
        static fn teleport_dimension(id: JString, dimension: jint, x: jdouble, y: jdouble, z: jdouble, yaw: jfloat, pitch: jfloat) -> jboolean
    },
    native_method! { static fn highest_block_y(x: jint, z: jint) -> jint },
    native_method! { static fn enter_dimension(dimension: jint) -> jint },
    native_method! { static fn respawn_point(id: JString) -> jdouble[] },
    native_method! {
        static fn set_respawn_point(id: JString, dimension: jint, x: jint, y: jint, z: jint, forced: jboolean, clear: jboolean) -> jboolean
    },
    native_method! { static fn world_border(dimension: jint) -> jdouble[] },
    native_method! { static fn set_world_border(dimension: jint, what: jint, a: jdouble, b: jdouble) -> jboolean },
    native_method! {
        static fn play_sound(x: jdouble, y: jdouble, z: jdouble, sound: JString, volume: jfloat, pitch: jfloat, source: jint, seed: jlong)
    },
    // entities
    native_method! { static fn entity_ids() -> jint[] },
    native_method! { static fn entity_state(entity_id: jint) -> jdouble[] },
    native_method! { static fn entity_uuid(entity_id: jint) -> JString },
    native_method! { static fn entity_stack(entity_id: jint) -> java.lang.Object[] },
    native_method! {
        static fn spawn_item(
            x: jdouble,
            y: jdouble,
            z: jdouble,
            vx: jdouble,
            vy: jdouble,
            vz: jdouble,
            ints: jint[],
            strs: java.lang.String[],
        ) -> jint
    },
    native_method! { static fn remove_entity(entity_id: jint) -> jboolean },
    native_method! { static fn teleport_entity(entity_id: jint, x: jdouble, y: jdouble, z: jdouble) -> jboolean },
    native_method! { static fn set_entity_velocity(entity_id: jint, vx: jdouble, vy: jdouble, vz: jdouble) -> jboolean },
    native_method! { static fn set_entity_item(entity_id: jint, ints: jint[], strs: java.lang.String[]) -> jboolean },
    native_method! { static fn item_state(entity_id: jint) -> jlong[] },
    native_method! { static fn item_actor(entity_id: jint, which: jint) -> JString },
    native_method! {
        static fn set_item_state(
            entity_id: jint, pickup_delay: jlong, ticks: jlong, age: jlong, unlimited: jboolean,
            gravity: jboolean, owner: JString, thrower: JString
        ) -> jboolean
    },
    native_method! { static fn light_at(x: jint, y: jint, z: jint) -> jint },
    native_method! { static fn biome_at(x: jint, y: jint, z: jint) -> JString },
    native_method! { static fn power_from(x: jint, y: jint, z: jint, face: jint) -> jint },
    native_method! {
        static fn block_drops(x: jint, y: jint, z: jint, ints: jint[], strs: java.lang.String[]) -> java.lang.Object[]
    },
    native_method! {
        static fn break_naturally(x: jint, y: jint, z: jint, ints: jint[], strs: java.lang.String[], drop_loot: jboolean) -> jboolean
    },
    native_method! { static fn set_default_game_mode(mode: jint) },
    native_method! { static fn server_settings() -> jint[] },
    native_method! { static fn block_props(state: jint) -> jdouble[] },
    native_method! { static fn recipe_data() -> jint[] },
    native_method! { static fn recipe_names() -> java.lang.String[] },
    native_method! { static fn cooking_data() -> jint[] },
    native_method! { static fn cooking_names() -> java.lang.String[] },
    native_method! { static fn is_preferred_tool(state: jint, item: jint) -> jboolean },
    native_method! { static fn tag_names(registry: jint) -> java.lang.String[] },
    native_method! { static fn tag_members(registry: jint, name: JString) -> java.lang.String[] },
    native_method! { static fn match_crafting(items: jint[], width: jint, height: jint) -> jint },
    // players
    native_method! { static fn send_message(id: JString, message: JString) -> jboolean },
    native_method! { static fn broadcast_message(message: JString) },
    native_method! { static fn send_action_bar(id: JString, message: JString) -> jboolean },
    native_method! {
        static fn send_title(
            id: JString,
            title: JString,
            subtitle: JString,
            fade_in: jint,
            stay: jint,
            fade_out: jint,
        ) -> jboolean
    },
    native_method! {
        static fn play_sound_to(
            id: JString,
            x: jdouble,
            y: jdouble,
            z: jdouble,
            sound: JString,
            volume: jfloat,
            pitch: jfloat, source: jint, seed: jlong,
        ) -> jboolean
    },
    native_method! { static fn kick(id: JString, reason: JString) -> jboolean },
    native_method! {
        static fn teleport(id: JString, x: jdouble, y: jdouble, z: jdouble, yaw: jfloat, pitch: jfloat) -> jboolean
    },
    native_method! { static fn set_velocity(id: JString, vx: jdouble, vy: jdouble, vz: jdouble) -> jboolean },
    native_method! { static fn set_game_mode(id: JString, game_mode: jint) -> jboolean },
    native_method! { static fn set_health(id: JString, health: jfloat) -> jboolean },
    native_method! { static fn damage(id: JString, amount: jfloat) -> jboolean },
    native_method! { static fn set_food(id: JString, food: jint, saturation: jfloat) -> jboolean },
    native_method! { static fn experience(id: JString) -> jint[] },
    native_method! { static fn set_experience(id: JString, level: jint, progress: jfloat, total: jint) -> jboolean },
    native_method! { static fn give_experience(id: JString, amount: jint) -> jboolean },
    native_method! { static fn give_experience_levels(id: JString, amount: jint) -> jboolean },
    native_method! { static fn set_player_list_name(id: JString, name: JString) -> jboolean },
    native_method! { static fn set_player_list_header_footer(id: JString, header: JString, footer: JString) -> jboolean },
    native_method! {
        static fn set_sidebar(
            id: JString,
            title: JString,
            texts: java.lang.String[],
            scores: jint[],
        ) -> jboolean
    },
    // inventories
    native_method! { static fn inventory(id: JString) -> java.lang.Object[] },
    native_method! { static fn slot(id: JString, kind: jint, index: jint) -> java.lang.Object[] },
    native_method! {
        static fn set_slot(
            id: JString,
            kind: jint,
            index: jint,
            ints: jint[],
            strs: java.lang.String[],
        ) -> jboolean
    },
    native_method! { static fn give_item(id: JString, ints: jint[], strs: java.lang.String[]) -> jint },
    native_method! { static fn set_held_slot(id: JString, slot: jint) -> jboolean },
    // containers
    native_method! { static fn create_container(rows: jint, title: JString) -> jlong },
    native_method! { static fn remove_container(container: jlong) -> jboolean },
    native_method! { static fn block_container(x: jint, y: jint, z: jint) -> jlong },
    native_method! { static fn container_items(container: jlong) -> java.lang.Object[] },
    native_method! {
        static fn set_container_slot(
            container: jlong,
            slot: jint,
            ints: jint[],
            strs: java.lang.String[],
        ) -> jboolean
    },
    native_method! { static fn ender_items(id: JString) -> java.lang.Object[] },
    native_method! {
        static fn set_ender_slot(
            id: JString,
            slot: jint,
            ints: jint[],
            strs: java.lang.String[],
        ) -> jboolean
    },
    native_method! {
        static fn send_equipment(
            id: JString,
            entity_id: jint,
            slot: jint,
            ints: jint[],
            strs: java.lang.String[],
        ) -> jboolean
    },
    native_method! { static fn container_viewers(container: jlong) -> java.lang.String[] },
    native_method! { static fn open_container(id: JString, container: jlong) -> jboolean },
    native_method! { static fn open_crafting_table(id: JString) -> jboolean },
    native_method! { static fn close_container(id: JString) -> jboolean },
    native_method! { static fn open_container_of(id: JString) -> jlong },
    native_method! { static fn enchantment_offers(id: jlong) -> jint[] },
    native_method! { static fn set_enchantment_offers(id: jlong, values: jint[]) -> jboolean },
    native_method! { static fn anvil_state(id: jlong) -> jint[] },
    native_method! { static fn anvil_rename(id: jlong) -> java.lang.String },
    native_method! { static fn set_anvil_state(id: jlong, values: jint[]) -> jboolean },
    native_method! { static fn ext_call(op: JString, args: java.lang.String[]) -> java.lang.String[] },
    native_method! {
        static fn ext_call_items(op: JString, args: java.lang.String[], ints: jint[], strs: java.lang.String[]) -> java.lang.String[]
    },
    native_method! {
        static fn ext_call_stacks(op: JString, args: java.lang.String[], ints: jint[], strs: java.lang.String[]) -> java.lang.Object[]
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stashed_panic_is_re_raised_once_with_its_payload() {
        assert!(!is_poisoned());
        resume_poison(); // nothing stashed: no-op
        poison(Box::new("first".to_owned()));
        poison(Box::new("second".to_owned()));
        assert!(is_poisoned());
        let payload = catch_unwind(resume_poison).unwrap_err();
        assert_eq!(payload.downcast_ref::<String>().unwrap(), "first");
        assert!(!is_poisoned());
        resume_poison();
    }

    #[test]
    fn payload_text_reads_both_panic_flavours() {
        assert_eq!(payload_text(&"a"), "a");
        assert_eq!(payload_text(&"b".to_owned()), "b");
        assert_eq!(payload_text(&5_u8), "(no message)");
    }
}
