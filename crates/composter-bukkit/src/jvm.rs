//! JVM creation and calls into `dev.composter.bridge.Bridge`.

use std::path::PathBuf;

use jni::errors::Error as JniError;
use jni::objects::{JClass, JDoubleArray, JIntArray, JObject, JObjectArray, JString};
use jni::refs::Global;
use jni::{Env, InitArgsBuilder, JValue, JavaVM, jni_sig, jni_str};
use composter_core::extension::{
    BedEnterResult, CommandSource, Event, FishState, PreLoginResult, RaidKind, RaidStopReason,
    TeleportCause,
};
use composter_core::session::{ContainerKind, Position, Rotation};
use composter_world::BlockState;

use crate::codec::{
    encode_damage_cause, encode_edition, encode_face, encode_game_mode, encode_hand,
    encode_interact_action, encode_inventory_op, encode_stack,
};
use crate::natives::{self, int_array, string_array, string_array_from_owned};
use crate::{BukkitConfig, BukkitError};

/// A running JVM with the bridge booted.
pub(crate) struct Jvm {
    vm: JavaVM,
    bridge: Global<JClass<'static>>,
}

/// Flag bits returned by `Bridge.on*` event methods.
const CANCELLED: i32 = 1;
const HANDLED: i32 = 2;
const FLAG: i32 = 4;

fn jni_err(context: &str, error: impl std::fmt::Display) -> BukkitError {
    BukkitError::Jni(format!("{context}: {error}"))
}

impl Jvm {
    /// Creates the JVM, registers the natives and boots the bridge (which loads and enables
    /// plugins). Must run on the tick thread inside [`crate::scope::enter`].
    pub(crate) fn start(config: &BukkitConfig) -> Result<Self, BukkitError> {
        let args = Self::init_args(config)?;
        let library = config.jvm_library();
        let vm = JavaVM::with_libjvm(args, || Ok::<PathBuf, jni::errors::StartJvmError>(library))
            .map_err(|e| BukkitError::JvmStart(e.to_string()))?;
        let plugins_dir = config.plugins_dir.to_string_lossy().into_owned();
        natives::set_exit_hook(config.on_jvm_exit.clone());
        let booted = vm.attach_current_thread(|env| -> Result<_, JniError> {
            let natives_class = env.load_class(jni_str!("dev.composter.bridge.Natives"))?;
            // SAFETY: every entry of `NATIVES` was built by `native_method!`, which checks at
            // compile time that the Rust function matches the declared JNI signature, and
            // they are registered on the class that declares those exact `native` methods.
            unsafe { env.register_native_methods(&natives_class, natives::NATIVES)? };
            let bridge = env.load_class(jni_str!("dev.composter.bridge.Bridge"))?;
            let path = JString::from_str(env, &plugins_dir)?;
            let result = env.call_static_method(
                &bridge,
                jni_str!("boot"),
                jni_sig!((java.lang.String) -> java.lang.String),
                &[JValue::Object(&path)],
            )?;
            let message = result.l()?;
            if !message.is_null() {
                let message = JString::cast_local(env, message)?;
                let text = message.try_to_string(env)?;
                return Ok(Err(BukkitError::Boot(text)));
            }
            Ok(Ok(env.new_global_ref(&bridge)?))
        });
        // A panic in the core during boot must reach the caller, not be reported as a Java error.
        natives::resume_poison();
        let bridge = booted.map_err(|e| jni_err("JVM setup", e))??;
        Ok(Jvm { vm, bridge })
    }

    fn init_args(config: &BukkitConfig) -> Result<jni::InitArgs<'static>, BukkitError> {
        let mut builder = InitArgsBuilder::new()
            .option(format!("-Djava.class.path={}", config.class_path()?))
            .option("-Xrs")
            .option("-Djava.awt.headless=true")
            .option("-Dfile.encoding=UTF-8")
            .option("-Dstdout.encoding=UTF-8")
            .option("-Dstderr.encoding=UTF-8");
        for arg in &config.extra_jvm_args {
            builder = builder.option(arg.clone());
        }
        builder
            .build()
            .map_err(|e| BukkitError::JvmStart(e.to_string()))
    }

    /// What connection threads call into (see [`crate::hooks`]).
    pub(crate) fn hook_target(&self) -> Result<crate::hooks::Target, BukkitError> {
        let bridge = self
            .vm
            .attach_current_thread(|env| env.new_global_ref(&self.bridge))
            .map_err(|e| jni_err("hook target", e))?;
        Ok(crate::hooks::Target {
            vm: self.vm.clone(),
            bridge,
        })
    }

    /// Calls a static `void` method without arguments on the bridge.
    pub(crate) fn call_void(&self, name: &'static jni::strings::JNIStr) -> Result<(), BukkitError> {
        let result = self
            .vm
            .attach_current_thread(|env| -> Result<(), JniError> {
                env.call_static_method(&self.bridge, name, jni_sig!(() -> void), &[])?;
                Ok(())
            });
        // Re-raise a panic of the core that Java may have seen (and even swallowed) meanwhile.
        natives::resume_poison();
        result.map_err(|e| jni_err("call into Java", e))
    }

    /// One tick of the bridge; returns which hot events a plugin listens to now
    /// ([`composter_core::extension::interest`]), or a negative number when the tick failed.
    pub(crate) fn tick(&self) -> Result<i32, BukkitError> {
        let result = self
            .vm
            .attach_current_thread(|env| -> Result<i32, JniError> {
                env.call_static_method(&self.bridge, jni_str!("tick"), jni_sig!(() -> jint), &[])?
                    .i()
            });
        natives::resume_poison();
        result.map_err(|e| jni_err("call into Java", e))
    }

    /// Dispatches a core [`Event`] to the matching `Bridge.on*` method and writes its outcome back.
    pub(crate) fn dispatch_event(&self, event: &mut Event) -> Result<(), BukkitError> {
        let result = self
            .vm
            .attach_current_thread(|env| -> Result<(), JniError> {
                dispatch_in_env(env, &self.bridge, event)
            });
        natives::resume_poison();
        result.map_err(|e| jni_err("dispatch event", e))
    }
}

fn dispatch_in_env(
    env: &mut Env<'_>,
    bridge: &Global<JClass<'static>>,
    event: &mut Event,
) -> Result<(), JniError> {
    match event {
        Event::PlayerLogin { profile, refuse } => {
            let uuid = JString::from_str(env, profile.uuid.to_string())?;
            let name = JString::from_str(env, &profile.name)?;
            let edition = encode_edition(profile.edition);
            let io = string_array(env, &[refuse.as_deref()])?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerLogin"),
                    jni_sig!((java.lang.String, java.lang.String, jint, java.lang.String[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Object(&name),
                        JValue::Int(edition),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *refuse = read_opt_string(env, &io, 0)?;
            }
        }
        Event::PlayerPreLogin { name, uuid, address, decision } => {
            let uuid = JString::from_str(env, uuid.to_string())?;
            let name = JString::from_str(env, name.as_str())?;
            let address = JString::from_str(env, address.map(|a| a.to_string()).unwrap_or_default())?;
            let refused = decision.result != PreLoginResult::Allowed;
            let io = string_array(env, &[refused.then_some(decision.message.as_str())])?;
            let code = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerPreLogin"),
                    jni_sig!((java.lang.String, java.lang.String, java.lang.String, jint, java.lang.String[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Object(&name),
                        JValue::Object(&address),
                        JValue::Int(crate::hooks::encode_result(decision.result)),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if code >= 0 {
                decision.result = crate::hooks::decode_result(code);
                decision.message = read_opt_string(env, &io, 0)?.unwrap_or_default();
            }
        }
        Event::PlayerCommandSend { player, commands } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let names = string_array_from_owned(env, commands)?;
            let out = JObjectArray::<JObject>::new(env, 1, JObject::null())?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onCommandSend"),
                    jni_sig!((java.lang.String, java.lang.String[], java.lang.Object[]) -> jint),
                    &[JValue::Object(&uuid), JValue::Object(&names), JValue::Object(&out)],
                )?
                .i()?;
            if flags >= 0 {
                let left = out.get_element(env, 0)?;
                if !left.is_null() {
                    let left = JObjectArray::<JString>::cast_local(env, left)?;
                    *commands = natives::read_string_array(env, &left)?;
                }
            }
        }
        Event::TabComplete { player, buffer, completions, cancelled } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let buffer = JString::from_str(env, buffer.as_str())?;
            let given = string_array_from_owned(env, completions)?;
            let out = JObjectArray::<JObject>::new(env, 1, JObject::null())?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onTabComplete"),
                    jni_sig!((java.lang.String, java.lang.String, java.lang.String[], java.lang.Object[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Object(&buffer),
                        JValue::Object(&given),
                        JValue::Object(&out),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
                let left = out.get_element(env, 0)?;
                if !*cancelled && !left.is_null() {
                    let left = JObjectArray::<JString>::cast_local(env, left)?;
                    *completions = natives::read_string_array(env, &left)?;
                }
            }
        }
        Event::PlayerJoin { player, message } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let io = string_array(env, &[message.as_deref()])?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerJoin"),
                    jni_sig!((java.lang.String, java.lang.String[]) -> jint),
                    &[JValue::Object(&uuid), JValue::Object(&io)],
                )?
                .i()?;
            if flags >= 0 {
                *message = read_opt_string(env, &io, 0)?;
            }
        }
        Event::PlayerQuit { player, message } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let io = string_array(env, &[message.as_deref()])?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerQuit"),
                    jni_sig!((java.lang.String, java.lang.String[]) -> jint),
                    &[JValue::Object(&uuid), JValue::Object(&io)],
                )?
                .i()?;
            if flags >= 0 {
                *message = read_opt_string(env, &io, 0)?;
            }
        }
        Event::PlayerChat {
            player,
            message,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let io = string_array(env, &[Some(message.as_str())])?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerChat"),
                    jni_sig!((java.lang.String, java.lang.String[]) -> jint),
                    &[JValue::Object(&uuid), JValue::Object(&io)],
                )?
                .i()?;
            if flags >= 0 {
                if let Some(changed) = read_opt_string(env, &io, 0)? {
                    *message = changed;
                }
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerMove {
            player,
            from,
            to,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let mut doubles = [
                from.0.x,
                from.0.y,
                from.0.z,
                f64::from(from.1.yaw),
                f64::from(from.1.pitch),
                to.0.x,
                to.0.y,
                to.0.z,
                f64::from(to.1.yaw),
                f64::from(to.1.pitch),
            ];
            let d = JDoubleArray::new(env, doubles.len())?;
            d.set_region(env, 0, &doubles)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerMove"),
                    jni_sig!((java.lang.String, jdouble[]) -> jint),
                    &[JValue::Object(&uuid), JValue::Object(&d)],
                )?
                .i()?;
            if flags >= 0 {
                d.get_region(env, 0, &mut doubles)?;
                *to = (
                    Position {
                        x: doubles[5],
                        y: doubles[6],
                        z: doubles[7],
                    },
                    Rotation {
                        yaw: doubles[8] as f32,
                        pitch: doubles[9] as f32,
                    },
                );
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerToggleSneak { player, sneaking } => {
            let uuid = JString::from_str(env, player.to_string())?;
            env.call_static_method(
                bridge,
                jni_str!("onPlayerToggleSneak"),
                jni_sig!((java.lang.String, jboolean) -> jint),
                &[JValue::Object(&uuid), JValue::Bool(*sneaking)],
            )?
            .i()?;
        }
        Event::PlayerToggleSprint { player, sprinting } => {
            let uuid = JString::from_str(env, player.to_string())?;
            env.call_static_method(
                bridge,
                jni_str!("onPlayerToggleSprint"),
                jni_sig!((java.lang.String, jboolean) -> jint),
                &[JValue::Object(&uuid), JValue::Bool(*sprinting)],
            )?
            .i()?;
        }
        Event::PlayerInteract {
            player,
            action,
            hand,
            pos,
            face,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let (has_pos, x, y, z) = match pos {
                Some(p) => (true, p.x, p.y, p.z),
                None => (false, 0, 0, 0),
            };
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerInteract"),
                    jni_sig!((java.lang.String, jint, jint, jboolean, jint, jint, jint, jint) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(encode_interact_action(*action)),
                        JValue::Int(encode_hand(*hand)),
                        JValue::Bool(has_pos),
                        JValue::Int(x),
                        JValue::Int(y),
                        JValue::Int(z),
                        JValue::Int(encode_face(*face)),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::BlockBreak {
            player,
            pos,
            state,
            drop_items,
            exp,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let io = int_array(env, &[*exp])?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onBlockBreak"),
                    jni_sig!((java.lang.String, jint, jint, jint, jint, jboolean, jint[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(pos.x),
                        JValue::Int(pos.y),
                        JValue::Int(pos.z),
                        JValue::Int(i32::try_from(state.0).unwrap_or(0)),
                        JValue::Bool(*drop_items),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
                *drop_items = flags & FLAG != 0;
                let mut out = [*exp];
                io.get_region(env, 0, &mut out)?;
                *exp = out[0].max(0);
            }
        }
        Event::BlockPlace {
            player,
            pos,
            state,
            replaced,
            hand,
            others,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let state_i32 = i32::try_from(state.0).unwrap_or(0);
            let replaced_i32 = i32::try_from(replaced.0).unwrap_or(0);
            // `[state, (x, y, z, new state, replaced state) * n]`: the first block's state goes in and
            // out, the other blocks of a multi placement only in.
            let mut cells = vec![state_i32];
            for (at, new, was) in others.iter() {
                cells.extend([
                    at.x,
                    at.y,
                    at.z,
                    i32::try_from(new.0).unwrap_or(0),
                    i32::try_from(was.0).unwrap_or(0),
                ]);
            }
            let io = int_array(env, &cells)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onBlockPlace"),
                    jni_sig!((java.lang.String, jint, jint, jint, jint, jint, jint, jint[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(pos.x),
                        JValue::Int(pos.y),
                        JValue::Int(pos.z),
                        JValue::Int(state_i32),
                        JValue::Int(replaced_i32),
                        JValue::Int(encode_hand(*hand)),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                let mut out = [state_i32];
                io.get_region(env, 0, &mut out)?;
                if let Ok(new_state) = u32::try_from(out[0]) {
                    *state = BlockState(new_state);
                }
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::Command {
            source,
            line,
            handled,
        } => {
            let uuid = match source {
                CommandSource::Console => JString::null(),
                CommandSource::Player(id) => JString::from_str(env, id.to_string())?,
            };
            let line = JString::from_str(env, line)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onCommand"),
                    jni_sig!((java.lang.String, java.lang.String) -> jint),
                    &[JValue::Object(&uuid), JValue::Object(&line)],
                )?
                .i()?;
            if flags >= 0 {
                *handled = flags & HANDLED != 0;
            }
        }
        Event::CommandSuggestions {
            player,
            line,
            suggestions,
        } => {
            let player = JString::from_str(env, player.to_string())?;
            let line = JString::from_str(env, line)?;
            let values = env
                .call_static_method(
                    bridge,
                    jni_str!("onCommandSuggestions"),
                    jni_sig!((java.lang.String, java.lang.String) -> java.lang.String[]),
                    &[JValue::Object(&player), JValue::Object(&line)],
                )?
                .l()?;
            let values = JObjectArray::<JString>::cast_local(env, values)?;
            *suggestions = natives::read_string_array(env, &values)?;
        }
        Event::ItemSpawn {
            stack,
            position,
            cancelled,
        } => {
            let packed = encode_stack(Some(stack));
            let ints = int_array(env, &packed.ints)?;
            let strs = string_array_from_owned(env, &packed.strs)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onItemSpawn"),
                    jni_sig!((jint[], java.lang.String[], jdouble, jdouble, jdouble) -> jint),
                    &[
                        JValue::Object(&ints),
                        JValue::Object(&strs),
                        JValue::Double(position.x),
                        JValue::Double(position.y),
                        JValue::Double(position.z),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::ItemDespawn {
            entity_id,
            cancelled,
            ..
        } => {
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onItemDespawn"),
                    jni_sig!((jint) -> jint),
                    &[JValue::Int(*entity_id)],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerDropItem {
            player,
            stack,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let packed = encode_stack(Some(stack));
            let ints = int_array(env, &packed.ints)?;
            let strs = string_array_from_owned(env, &packed.strs)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerDropItem"),
                    jni_sig!((java.lang.String, jint[], java.lang.String[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Object(&ints),
                        JValue::Object(&strs),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerPickupItem {
            player,
            entity_id,
            stack,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let packed = encode_stack(Some(stack));
            let ints = int_array(env, &packed.ints)?;
            let strs = string_array_from_owned(env, &packed.strs)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerPickupItem"),
                    jni_sig!((java.lang.String, jint, jint[], java.lang.String[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(*entity_id),
                        JValue::Object(&ints),
                        JValue::Object(&strs),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerDamage {
            player,
            cause,
            amount,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let (cause_id, attacker_id) = encode_damage_cause(*cause);
            let attacker = match attacker_id {
                Some(id) => JString::from_str(env, id.to_string())?,
                None => JString::null(),
            };
            let mut io_vals = [f64::from(*amount)];
            let io = JDoubleArray::new(env, 1)?;
            io.set_region(env, 0, &io_vals)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerDamage"),
                    jni_sig!((java.lang.String, jint, java.lang.String, jdouble[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(cause_id),
                        JValue::Object(&attacker),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                io.get_region(env, 0, &mut io_vals)?;
                *amount = io_vals[0] as f32;
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerDeath {
            player,
            message,
            keep_inventory,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let io = string_array(env, &[message.as_deref()])?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerDeath"),
                    jni_sig!((java.lang.String, jboolean, java.lang.String[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Bool(*keep_inventory),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *message = read_opt_string(env, &io, 0)?;
                *keep_inventory = flags & FLAG != 0;
            }
        }
        Event::PlayerRespawn {
            player,
            position,
            dimension,
            bed_spawn,
            anchor_spawn,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let mut io_vals = [position.x, position.y, position.z];
            let io = JDoubleArray::new(env, 3)?;
            io.set_region(env, 0, &io_vals)?;
            let meta = int_array(
                env,
                &[
                    dimension.index() as i32,
                    i32::from(*bed_spawn),
                    i32::from(*anchor_spawn),
                ],
            )?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerRespawn"),
                    jni_sig!((java.lang.String, jint[], jdouble[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Object(&meta),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                io.get_region(env, 0, &mut io_vals)?;
                *position = Position {
                    x: io_vals[0],
                    y: io_vals[1],
                    z: io_vals[2],
                };
                let mut meta_vals = [0i32; 3];
                meta.get_region(env, 0, &mut meta_vals)?;
                if let Some(d) = usize::try_from(meta_vals[0])
                    .ok()
                    .and_then(composter_world::Dimension::from_index)
                {
                    *dimension = d;
                }
            }
        }
        Event::PlayerBedEnter {
            player,
            bed,
            result,
            allow,
            cancelled,
        } => {
            let result_code = match result {
                BedEnterResult::Ok => 0.0,
                BedEnterResult::NotPossibleHere => 1.0,
                BedEnterResult::NotPossibleNow => 2.0,
                BedEnterResult::TooFarAway => 3.0,
                BedEnterResult::NotSafe => 4.0,
                BedEnterResult::OtherProblem => 5.0,
            };
            let mut nums = [f64::from(bed.x), f64::from(bed.y), f64::from(bed.z), result_code, -1.0];
            let out = rich_event(env, bridge, "bed_enter", &[player.to_string()], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                *allow = match nums[4] as i32 {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                };
            }
        }
        Event::PlayerBedLeave { player, bed } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let pos = int_array(env, &[bed.x, bed.y, bed.z])?;
            env.call_static_method(
                bridge,
                jni_str!("onPlayerBedLeave"),
                jni_sig!((java.lang.String, jint[]) -> jint),
                &[JValue::Object(&uuid), JValue::Object(&pos)],
            )?
            .i()?;
        }
        Event::PlayerSpawnChange {
            player,
            location,
            cause,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            // {present, dimension, x, y, z}
            let start = match location {
                Some((d, p)) => [1, d.index() as i32, p.x, p.y, p.z],
                None => [0; 5],
            };
            let io = int_array(env, &start)?;
            let cause_id = match cause {
                composter_core::extension::SpawnChangeCause::Bed => 0,
                composter_core::extension::SpawnChangeCause::RespawnAnchor => 1,
                composter_core::extension::SpawnChangeCause::Command => 2,
                composter_core::extension::SpawnChangeCause::Plugin => 3,
            };
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerSpawnChange"),
                    jni_sig!((java.lang.String, jint, jint[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(cause_id),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                let mut out = [0i32; 5];
                io.get_region(env, 0, &mut out)?;
                *location = if out[0] == 0 {
                    None
                } else {
                    usize::try_from(out[1])
                        .ok()
                        .and_then(composter_world::Dimension::from_index)
                        .map(|d| (d, composter_world::BlockPos::new(out[2], out[3], out[4])))
                        .or(*location)
                };
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerPortal {
            player,
            from_dimension,
            to_dimension,
            from,
            to,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let dims = int_array(
                env,
                &[from_dimension.index() as i32, to_dimension.index() as i32],
            )?;
            let mut io_vals = [from.x, from.y, from.z, to.x, to.y, to.z];
            let io = JDoubleArray::new(env, 6)?;
            io.set_region(env, 0, &io_vals)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerPortal"),
                    jni_sig!((java.lang.String, jint[], jdouble[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Object(&dims),
                        JValue::Object(&io),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                io.get_region(env, 0, &mut io_vals)?;
                *to = Position {
                    x: io_vals[3],
                    y: io_vals[4],
                    z: io_vals[5],
                };
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerChangedWorld {
            player,
            from_dimension,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            env.call_static_method(
                bridge,
                jni_str!("onPlayerChangedWorld"),
                jni_sig!((java.lang.String, jint) -> jint),
                &[
                    JValue::Object(&uuid),
                    JValue::Int(from_dimension.index() as i32),
                ],
            )?
            .i()?;
        }
        Event::FoodLevelChange {
            player,
            food,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let io = int_array(env, &[i32::from(*food)])?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onFoodLevelChange"),
                    jni_sig!((java.lang.String, jint[]) -> jint),
                    &[JValue::Object(&uuid), JValue::Object(&io)],
                )?
                .i()?;
            if flags >= 0 {
                let mut out = [i32::from(*food)];
                io.get_region(env, 0, &mut out)?;
                *food = out[0].clamp(0, 20) as u8;
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerItemConsume {
            player,
            stack,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let packed = encode_stack(Some(stack));
            let ints = int_array(env, &packed.ints)?;
            let strs = string_array_from_owned(env, &packed.strs)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerItemConsume"),
                    jni_sig!((java.lang.String, jint[], java.lang.String[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Object(&ints),
                        JValue::Object(&strs),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerHeldSlot {
            player,
            from,
            to,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerHeldSlot"),
                    jni_sig!((java.lang.String, jint, jint) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(i32::from(*from)),
                        JValue::Int(i32::from(*to)),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerGameMode {
            player,
            game_mode,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerGameMode"),
                    jni_sig!((java.lang.String, jint) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(encode_game_mode(*game_mode)),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::InventoryAction {
            player,
            op,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let (op_ints, packed) = encode_inventory_op(op);
            let op_arr: JIntArray<'_> = int_array(env, &op_ints)?;
            let ints = int_array(env, &packed.ints)?;
            let strs = string_array_from_owned(env, &packed.strs)?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onInventoryAction"),
                    jni_sig!((java.lang.String, jint[], jint[], java.lang.String[]) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Object(&op_arr),
                        JValue::Object(&ints),
                        JValue::Object(&strs),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::ContainerOpen {
            player,
            kind,
            pos,
            entity,
            cancelled,
        } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let (kind_id, rows) = match kind {
                ContainerKind::Generic { rows } => (0, i32::from(*rows)),
                // The screens of the enchanting table, anvil, grindstone, stonecutter, loom,
                // cartography table and smithing table open as a block-less table view for
                // plugins.
                ContainerKind::CraftingTable
                | ContainerKind::Enchanting
                | ContainerKind::Anvil
                | ContainerKind::Grindstone
                | ContainerKind::Stonecutter
                | ContainerKind::Loom
                | ContainerKind::Cartography
                | ContainerKind::Smithing
                | ContainerKind::Lectern
                | ContainerKind::Beacon
                | ContainerKind::Merchant
                | ContainerKind::Mount { .. } => (1, 0),
                ContainerKind::Furnace(_) => (0, 0),
                ContainerKind::ShulkerBox { .. } => (0, 3),
                ContainerKind::Hopper => (0, 1),
                ContainerKind::BrewingStand => (0, 0),
                ContainerKind::Dropper | ContainerKind::Dispenser | ContainerKind::Crafter => (0, 3),
            };
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onContainerOpen"),
                    jni_sig!((java.lang.String, jint, jint, jint, jint, jint, jint) -> jint),
                    &[
                        JValue::Object(&uuid),
                        JValue::Int(kind_id),
                        JValue::Int(rows),
                        JValue::Int(pos.x),
                        JValue::Int(pos.y),
                        JValue::Int(pos.z),
                        JValue::Int(entity.unwrap_or(-1)),
                    ],
                )?
                .i()?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::PlayerExpChange { player, amount } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let io = int_array(env, &[*amount])?;
            let flags = env
                .call_static_method(
                    bridge,
                    jni_str!("onPlayerExpChange"),
                    jni_sig!((java.lang.String, jint[]) -> jint),
                    &[JValue::Object(&uuid), JValue::Object(&io)],
                )?
                .i()?;
            if flags >= 0 {
                let mut out = [*amount];
                io.get_region(env, 0, &mut out)?;
                *amount = out[0];
            }
        }
        Event::PlayerLevelChange { player, old, new } => {
            let uuid = JString::from_str(env, player.to_string())?;
            env.call_static_method(
                bridge,
                jni_str!("onPlayerLevelChange"),
                jni_sig!((java.lang.String, jint, jint) -> jint),
                &[JValue::Object(&uuid), JValue::Int(*old), JValue::Int(*new)],
            )?;
        }
        Event::Explosion {
            entity,
            entity_source,
            center,
            radius,
            fire,
            blocks,
            cancelled,
            blocks_cancelled,
        } => {
            let strs = [
                entity.map(|e| e.to_string()).unwrap_or_default(),
                u8::from(*entity_source).to_string(),
            ];
            let mut nums = vec![
                f64::from(*radius),
                f64::from(u8::from(*fire)),
                center.x,
                center.y,
                center.z,
                blocks.len() as f64,
            ];
            for b in blocks.iter() {
                nums.extend([f64::from(b.x), f64::from(b.y), f64::from(b.z)]);
            }
            let flags = generic_event(env, bridge, "explosion", &strs, &mut nums)?;
            if flags >= 0 {
                let kept = nums.get(5).copied().unwrap_or(0.0) as usize;
                let mut out = Vec::new();
                for chunk in nums[6..].as_chunks::<3>().0.iter().take(kept) {
                    out.push(composter_world::BlockPos::new(
                        chunk[0] as i32,
                        chunk[1] as i32,
                        chunk[2] as i32,
                    ));
                }
                *blocks = out;
                *cancelled = flags & CANCELLED != 0;
                *blocks_cancelled = flags & FLAG != 0;
            }
        }
        Event::WeatherChange { dimension, raining, cancelled } => {
            let mut nums = vec![f64::from(u8::from(*raining))];
            nums.push(dimension.index() as f64);
            let flags = generic_event(env, bridge, "weather", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::ThunderChange {
            dimension,
            thundering,
            cancelled,
        } => {
            let mut nums = vec![f64::from(u8::from(*thundering))];
            nums.push(dimension.index() as f64);
            let flags = generic_event(env, bridge, "thunder", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::LightningStrike {
            dimension,
            position,
            cancelled,
        } => {
            let mut nums = vec![position.x, position.y, position.z];
            nums.push(dimension.index() as f64);
            let flags = generic_event(env, bridge, "lightning", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::BlockBurn {
            pos,
            igniter,
            cancelled,
        } => {
            let i = igniter.unwrap_or(*pos);
            let mut nums = vec![
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(u8::from(igniter.is_some())),
                f64::from(i.x),
                f64::from(i.y),
                f64::from(i.z),
            ];
            let flags = generic_event(env, bridge, "burn", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::BlockIgnite {
            pos,
            source,
            cause,
            state,
            cancelled,
        } => {
            let s = source.unwrap_or(*pos);
            let cause_id = match cause {
                composter_core::extension::IgniteCause::Spread => 0,
                composter_core::extension::IgniteCause::Lava => 1,
                composter_core::extension::IgniteCause::Lightning => 2,
                composter_core::extension::IgniteCause::Explosion => 3,
            };
            let mut nums = vec![
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(u8::from(source.is_some())),
                f64::from(s.x),
                f64::from(s.y),
                f64::from(s.z),
                f64::from(cause_id),
                f64::from(state.0),
            ];
            let flags = generic_event(env, bridge, "ignite", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::BlockFromTo {
            from,
            to,
            face,
            cancelled,
        } => {
            let mut nums = vec![
                f64::from(from.x),
                f64::from(from.y),
                f64::from(from.z),
                f64::from(to.x),
                f64::from(to.y),
                f64::from(to.z),
                f64::from(encode_face(Some(*face))),
            ];
            let flags = generic_event(env, bridge, "fromto", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::EffectChange {
            entity,
            effect,
            amplifier,
            duration,
            removed,
            cancelled,
        } => {
            let (player, id) = match entity {
                composter_core::extension::EntityRef::Player(u) => (u.to_string(), -1),
                composter_core::extension::EntityRef::Entity(id) => (String::new(), *id),
            };
            let mut nums = vec![
                f64::from(id),
                f64::from(*effect),
                f64::from(*amplifier),
                f64::from(*duration),
                f64::from(u8::from(*removed)),
            ];
            let flags = generic_event(env, bridge, "effect", &[player], &mut nums)?;
            if flags >= 0 {
                *amplifier = nums[2].clamp(0.0, 255.0) as u8;
                *duration = nums[3] as i32;
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::EntityResurrect { entity, cancelled } => {
            let (player, id) = match entity {
                composter_core::extension::EntityRef::Player(u) => (u.to_string(), -1),
                composter_core::extension::EntityRef::Entity(id) => (String::new(), *id),
            };
            let mut nums = vec![f64::from(id)];
            let flags = generic_event(env, bridge, "resurrect", &[player], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::EnchantItem { player, pos, button, hint, hint_level, offer_cost, enchantments, cancelled, .. } => {
            // A bounded list of registry ids and levels, returned in-place by the bridge.
            const MAX_ENCHANTMENTS: usize = 256;
            let mut nums = vec![0.0; 8 + MAX_ENCHANTMENTS * 2];
            nums[..8].copy_from_slice(&[f64::from(pos.x), f64::from(pos.y), f64::from(pos.z),
                f64::from(*button), f64::from(*offer_cost), f64::from(*hint),
                f64::from(*hint_level), enchantments.len().min(MAX_ENCHANTMENTS) as f64]);
            for (pair, enchant) in nums[8..].as_chunks_mut::<2>().0.iter_mut().zip(enchantments.iter()) {
                pair[0] = f64::from(enchant.id);
                pair[1] = f64::from(enchant.level);
            }
            let flags = generic_event(env, bridge, "enchant_item", &[player.to_string()], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
                if nums[4].is_finite() {
                    *offer_cost = (nums[4] as i32).max(0);
                }
                let count = (nums[7] as usize).min(MAX_ENCHANTMENTS);
                *enchantments = nums[8..].as_chunks::<2>().0.iter().take(count)
                    .filter(|pair| pair[0].is_finite() && pair[1].is_finite() && pair[0] >= 0.0 && pair[0] <= f64::from(u16::MAX) && pair[1] > 0.0 && pair[1] <= f64::from(u8::MAX))
                    .map(|pair| composter_core::session::Enchantment { id: pair[0] as u16, level: pair[1] as u8 }).collect();
            }
        }
        Event::PrepareItemEnchant { player, pos, seed, bookshelves, offers, cancelled, .. } => {
            let mut nums = [0.0; 15];
            nums[..6].copy_from_slice(&[f64::from(pos.x), f64::from(pos.y), f64::from(pos.z),
                f64::from(*bookshelves), f64::from(*seed), if *cancelled { 1.0 } else { 0.0 }]);
            for (out, offer) in nums[6..].as_chunks_mut::<3>().0.iter_mut().zip(offers.iter()) {
                out.copy_from_slice(&[f64::from(offer.cost), f64::from(offer.enchantment), f64::from(offer.level)]);
            }
            let flags = generic_event(env, bridge, "prepare_enchant", &[player.to_string()], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
                for (offer, values) in offers.iter_mut().zip(nums[6..].as_chunks::<3>().0.iter()) {
                    if values.iter().all(|v| v.is_finite()) {
                        offer.cost = values[0] as i32;
                        offer.enchantment = values[1] as i32;
                        offer.level = values[2] as i32;
                    }
                }
            }
        }
        Event::PrepareAnvil { player, rename, result, cost, repair_count, maximum_cost, .. } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let rename = match rename { Some(name) => JString::from_str(env, name.as_str())?, None => JString::null() };
            let packed = encode_stack(result.as_ref());
            let ints = int_array(env, &packed.ints)?;
            let strs = string_array_from_owned(env, &packed.strs)?;
            let costs = int_array(env, &[*cost, i32::from(*repair_count), *maximum_cost])?;
            let output = JObjectArray::<JObject>::new(env, 2, JObject::null())?;
            let flags = env.call_static_method(bridge, jni_str!("onPrepareAnvil"),
                jni_sig!((java.lang.String, java.lang.String, jint[], jint[], java.lang.String[], java.lang.Object[]) -> jint),
                &[JValue::Object(&uuid), JValue::Object(&rename), JValue::Object(&costs), JValue::Object(&ints), JValue::Object(&strs), JValue::Object(&output)])?.i()?;
            if flags >= 0 {
                let ints_object = output.get_element(env, 0)?;
                let strs_object = output.get_element(env, 1)?;
                let out_ints = JIntArray::cast_local(env, ints_object)?;
                let out_strs = JObjectArray::<JString>::cast_local(env, strs_object)?;
                let mut values = vec![0; out_ints.len(env)?];
                out_ints.get_region(env, 0, &mut values)?;
                let texts = natives::read_string_array(env, &out_strs)?;
                if let Ok(stack) = crate::codec::decode_single_stack(&values, &texts) {
                    let mut changes = [0; 3];
                    costs.get_region(env, 0, &mut changes)?;
                    *result = stack;
                    *cost = changes[0];
                    *repair_count = changes[1].clamp(0, 255) as u8;
                    *maximum_cost = changes[2].max(1);
                }
            }
        }
        Event::MobSpawn {
            entity_id,
            position,
            reason,
            cancelled,
        } => {
            let mut nums = vec![f64::from(*entity_id), position.x, position.y, position.z];
            let reason = reason.map(str::to_owned).unwrap_or_default();
            let flags = generic_event(env, bridge, "mob_spawn", &[reason], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::MobDamage {
            entity_id,
            amount,
            attacker,
            cancelled,
        } => {
            let mut nums = vec![f64::from(*entity_id), f64::from(*amount)];
            let who = attacker.map(|a| a.to_string()).unwrap_or_default();
            let flags = generic_event(env, bridge, "mob_damage", &[who], &mut nums)?;
            if flags >= 0 {
                *amount = nums[1] as f32;
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::MobDeath {
            entity_id,
            position,
            by_player,
        } => {
            let mut nums = vec![
                f64::from(*entity_id),
                position.x,
                position.y,
                position.z,
                f64::from(u8::from(*by_player)),
            ];
            generic_event(env, bridge, "mob_death", &[], &mut nums)?;
        }
        Event::VehicleEnter {
            rider,
            vehicle,
            cancelled,
        } => {
            let mut nums = vec![f64::from(*rider), f64::from(*vehicle)];
            let flags = generic_event(env, bridge, "vehicle_enter", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::VehicleExit {
            rider,
            vehicle,
            cancelled,
        } => {
            let mut nums = vec![f64::from(*rider), f64::from(*vehicle)];
            let flags = generic_event(env, bridge, "vehicle_exit", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::HangingBreak {
            entity_id,
            pos,
            cancelled,
        } => {
            let mut nums = vec![
                f64::from(*entity_id),
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
            ];
            let flags = generic_event(env, bridge, "hanging_break", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        Event::BlockGrow {
            pos,
            state,
            cancelled,
        } => {
            let mut nums = vec![
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(state.0),
            ];
            let flags = generic_event(env, bridge, "block_grow", &[], &mut nums)?;
            if flags >= 0 {
                *cancelled = flags & CANCELLED != 0;
            }
        }
        // Bedrock forms and raw plugin channels have no Bukkit event of their own.
        Event::PluginMessage { .. } | Event::FormResponse { .. } => {}
        Event::PlayerFish { player, state, hook, caught, entity, exp, cancelled } => {
            let state_code = match state {
                FishState::Fishing => 0.0,
                FishState::Bite => 1.0,
                FishState::CaughtFish => 2.0,
                FishState::CaughtEntity => 3.0,
                FishState::InGround => 4.0,
                FishState::FailedAttempt => 5.0,
                FishState::ReelIn => 6.0,
            };
            let mut nums = [state_code, f64::from(*hook), f64::from(*exp), f64::from(entity.unwrap_or(-1))];
            let out = rich_event(env, bridge, "fish", &[player.to_string()], &mut nums, caught.as_ref())?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                *exp = nums[2].max(0.0) as i32;
            }
        }
        Event::PlayerTeleport { player, cause, from_dimension, to_dimension, from, to, cancelled } => {
            let cause_code = match cause {
                TeleportCause::Command => 0.0,
                TeleportCause::EnderPearl => 1.0,
                TeleportCause::EndGateway => 2.0,
                TeleportCause::Spectate => 3.0,
                TeleportCause::Plugin => 4.0,
            };
            let mut nums = [
                cause_code,
                from_dimension.index() as f64,
                to_dimension.index() as f64,
                from.x, from.y, from.z,
                to.x, to.y, to.z,
            ];
            let out = rich_event(env, bridge, "teleport", &[player.to_string()], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                *to = Position { x: nums[6], y: nums[7], z: nums[8] };
            }
        }
        Event::PlayerKick { player, reason, cancelled } => {
            let out = rich_event(env, bridge, "kick", &[player.to_string(), reason.clone()], &mut [], None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                if let Some(text) = out.strs.get(1) {
                    reason.clone_from(text);
                }
            }
        }
        Event::WorldSave { dimension } => {
            rich_event(env, bridge, "world_save", &[], &mut [dimension.index() as f64], None)?;
        }
        Event::PlayerBucket { player, fill, pos, face, bucket, result, cancelled } => {
            let mut nums = [
                f64::from(*fill as u8),
                f64::from(pos.x), f64::from(pos.y), f64::from(pos.z),
                f64::from(encode_face(Some(*face))),
                f64::from(bucket.item), f64::from(bucket.count),
            ];
            let out = rich_event(env, bridge, "bucket", &[player.to_string()], &mut nums, Some(result))?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                if let Some(Some(stack)) = out.stack {
                    *result = stack;
                }
            }
        }
        Event::Raid { kind, raid, players, wave, leader, reason, cancelled } => {
            let csv = |ids: &[uuid::Uuid]| ids.iter().map(ToString::to_string).collect::<Vec<_>>().join(",");
            let mut nums = vec![
                match kind {
                    RaidKind::Trigger => 0.0,
                    RaidKind::SpawnWave => 1.0,
                    RaidKind::Finish => 2.0,
                    RaidKind::Stop => 3.0,
                },
                f64::from(raid.id),
                f64::from(raid.center.x),
                f64::from(raid.center.y),
                f64::from(raid.center.z),
                f64::from(raid.omen_level),
                f64::from(raid.status),
                f64::from(raid.spawned_groups),
                f64::from(raid.total_groups),
                raid.ticks_active as f64,
                f64::from(u8::from(raid.started)),
                f64::from(raid.total_health),
                match reason {
                    Some(RaidStopReason::Peace) => 0.0,
                    Some(RaidStopReason::Timeout) => 1.0,
                    Some(RaidStopReason::Finished) => 2.0,
                    Some(RaidStopReason::Unspawnable) => 3.0,
                    Some(RaidStopReason::NotInVillage) => 4.0,
                    Some(RaidStopReason::RuleDisabled) => 5.0,
                    None => -1.0,
                },
                f64::from(leader.unwrap_or(-1)),
                raid.raiders.len() as f64,
                wave.len() as f64,
            ];
            nums.extend(raid.raiders.iter().map(|&id| f64::from(id)));
            nums.extend(wave.iter().map(|&id| f64::from(id)));
            let strs = [csv(players), csv(&raid.heroes)];
            let out = rich_event(env, bridge, "raid", &strs, &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::SpawnerSpawn { entity_id, spawner, cancelled } => {
            let mut nums = [f64::from(*entity_id), f64::from(spawner.x), f64::from(spawner.y), f64::from(spawner.z)];
            let out = rich_event(env, bridge, "spawner_spawn", &[], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::BlockChange { kind, pos, state, source, cancelled } => {
            let mut nums = [
                match kind {
                    composter_core::extension::BlockChangeKind::Form => 0.0,
                    composter_core::extension::BlockChangeKind::Spread => 1.0,
                    composter_core::extension::BlockChangeKind::Fade => 2.0,
                },
                f64::from(pos.x), f64::from(pos.y), f64::from(pos.z),
                f64::from(state.0),
                f64::from(u8::from(source.is_some())),
                f64::from(source.map_or(0, |s| s.x)), f64::from(source.map_or(0, |s| s.y)), f64::from(source.map_or(0, |s| s.z)),
            ];
            let out = rich_event(env, bridge, "block_change", &[], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::EntityChangeBlock { entity_id, pos, state, cancelled } => {
            let mut nums = [f64::from(*entity_id), f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), f64::from(state.0)];
            let out = rich_event(env, bridge, "entity_change_block", &[], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::EntityCombust { entity, ticks, combuster, cancelled } => {
            let (player, id) = entity_ref_parts(entity);
            let mut nums = [f64::from(id), f64::from(*ticks), f64::from(combuster.unwrap_or(-1))];
            let out = rich_event(env, bridge, "entity_combust", &[player], &mut nums, None)?;
            if out.flags >= 0 {
                *ticks = nums[1] as i32;
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::InventoryMoveItem { source, destination, initiator, item, source_entity, destination_entity, cancelled } => {
            let mut nums = [
                f64::from(source.x), f64::from(source.y), f64::from(source.z),
                f64::from(destination.x), f64::from(destination.y), f64::from(destination.z),
                f64::from(initiator.x), f64::from(initiator.y), f64::from(initiator.z),
                f64::from(source_entity.unwrap_or(-1)), f64::from(destination_entity.unwrap_or(-1)),
            ];
            let out = rich_event(env, bridge, "move_item", &[], &mut nums, Some(item))?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                if let Some(Some(stack)) = out.stack {
                    *item = stack;
                } else if let Some(None) = out.stack {
                    item.count = 0;
                }
            }
        }
        Event::InventoryPickupItem { hopper, item_entity, hopper_entity, cancelled } => {
            let mut nums = [
                f64::from(hopper.x), f64::from(hopper.y), f64::from(hopper.z), f64::from(*item_entity),
                f64::from(hopper_entity.unwrap_or(-1)),
            ];
            let out = rich_event(env, bridge, "pickup_item", &[], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::BlockDispense { pos, item, facing, cancelled } => {
            let mut nums = [f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), f64::from(encode_face(Some(*facing)))];
            let out = rich_event(env, bridge, "dispense", &[], &mut nums, Some(item))?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                match out.stack {
                    Some(Some(stack)) => *item = stack,
                    Some(None) => item.count = 0,
                    None => {}
                }
            }
        }
        Event::FurnaceBurn { pos, fuel, burn_ticks, cancelled } => {
            let mut nums = [
                f64::from(pos.x), f64::from(pos.y), f64::from(pos.z),
                f64::from(fuel.item), f64::from(fuel.count), f64::from(*burn_ticks),
            ];
            let out = rich_event(env, bridge, "furnace_burn", &[], &mut nums, None)?;
            if out.flags >= 0 {
                *burn_ticks = nums[5].clamp(0.0, f64::from(u32::MAX)) as u32;
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::FurnaceSmelt { pos, source, result, cancelled } => {
            let mut nums = [
                f64::from(pos.x), f64::from(pos.y), f64::from(pos.z),
                f64::from(source.item), f64::from(source.count),
            ];
            let out = rich_event(env, bridge, "furnace_smelt", &[], &mut nums, Some(result))?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                match out.stack {
                    Some(Some(stack)) => *result = stack,
                    Some(None) => result.count = 0,
                    None => {}
                }
            }
        }
        Event::Brew { pos, ingredient, fuel, results, cancelled } => {
            let mut nums = [
                f64::from(pos.x), f64::from(pos.y), f64::from(pos.z),
                f64::from(ingredient.item), f64::from(ingredient.count), f64::from(*fuel),
            ];
            let packed = crate::codec::encode_stacks(results);
            let out = rich_event_stacks(env, bridge, "brew", &[], &mut nums, packed)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                if out.all.len() == 3 {
                    for (slot, stack) in results.iter_mut().zip(out.all) {
                        *slot = stack;
                    }
                }
            }
        }
        Event::ProjectileLaunch { entity_id, shooter, cancelled } => {
            let (player, id) = shooter.as_ref().map_or((String::new(), -1), entity_ref_parts);
            let mut nums = [f64::from(*entity_id), f64::from(id)];
            let out = rich_event(env, bridge, "projectile_launch", &[player], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::ProjectileHit { entity_id, hit_entity, hit_block, cancelled } => {
            let (player, id) = hit_entity.as_ref().map_or((String::new(), -1), entity_ref_parts);
            let (has_block, bx, by, bz, face) = match hit_block {
                Some((pos, face)) => (1.0, f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), f64::from(encode_face(Some(*face)))),
                None => (0.0, 0.0, 0.0, 0.0, 0.0),
            };
            let mut nums = [f64::from(*entity_id), f64::from(id), has_block, bx, by, bz, face];
            let out = rich_event(env, bridge, "projectile_hit", &[player], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::PlayerItemDamage { player, item, damage, cancelled } => {
            let mut nums = [f64::from(*damage)];
            let out = rich_event(env, bridge, "item_damage", &[player.to_string()], &mut nums, Some(item))?;
            if out.flags >= 0 {
                *damage = nums[0] as i32;
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::PlayerItemBreak { player, item } => {
            rich_event(env, bridge, "item_break", &[player.to_string()], &mut [], Some(item))?;
        }
        Event::EntityBreed { mother, father, child, breeder, experience, cancelled } => {
            let mut nums = [f64::from(*mother), f64::from(*father), f64::from(*experience), f64::from(*child)];
            let strs = [breeder.map(|u| u.to_string()).unwrap_or_default()];
            let out = rich_event(env, bridge, "breed", &strs, &mut nums, None)?;
            if out.flags >= 0 {
                *experience = nums[2] as i32;
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::EntityTame { entity_id, owner, cancelled } => {
            let mut nums = [f64::from(*entity_id)];
            let out = rich_event(env, bridge, "tame", &[owner.to_string()], &mut nums, None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::Occurrence { kind, strs, nums, stacks, cancelled } => {
            let packed = crate::codec::encode_stacks(stacks);
            let out = rich_event_stacks(env, bridge, kind, strs, nums, packed)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
                if (!stacks.is_empty() || out.set) && (out.all.len() == stacks.len() || out.set) {
                    *stacks = out.all;
                }
            }
        }
        Event::PrepareItemCraft { player, grid, result } => {
            let mut stacks = vec![result.clone()];
            stacks.extend(grid.iter().cloned());
            let packed = crate::codec::encode_stacks(&stacks);
            let out = rich_event_stacks(env, bridge, "prepare_craft", &[player.to_string()], &mut [], packed)?;
            if out.flags >= 0 && !out.all.is_empty() {
                *result = out.all[0].clone();
            }
        }
        Event::AdvancementDone { player, id } => {
            rich_event(env, bridge, "advancement_done", &[player.to_string(), id.clone()], &mut [], None)?;
        }
        Event::AdvancementCriterionGrant { player, id, criterion, cancelled } => {
            let out = rich_event(env, bridge, "advancement_criterion", &[player.to_string(), id.clone(), criterion.clone()], &mut [], None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::RecipeDiscover { player, recipe, cancelled } => {
            let out = rich_event(env, bridge, "recipe_discover", &[player.to_string(), recipe.clone()], &mut [], None)?;
            if out.flags >= 0 {
                *cancelled = out.flags & CANCELLED != 0;
            }
        }
        Event::ContainerClose { player, container } => {
            let uuid = JString::from_str(env, player.to_string())?;
            let (has_container, id) = match container {
                Some(c) => (true, i64::try_from(c.0).unwrap_or(-1)),
                None => (false, 0),
            };
            env.call_static_method(
                bridge,
                jni_str!("onContainerClose"),
                jni_sig!((java.lang.String, jboolean, jlong) -> jint),
                &[
                    JValue::Object(&uuid),
                    JValue::Bool(has_container),
                    JValue::Long(id),
                ],
            )?
            .i()?;
        }
    }
    Ok(())
}

/// What [`rich_event`] brings back.
struct RichOut {
    /// Flag bits; negative when the bridge did not handle the event.
    flags: i32,
    /// The strings, as the plugin left them.
    strs: Vec<String>,
    /// A replacement stack when a plugin set one (`Some(None)`: an empty stack).
    stack: Option<Option<composter_core::session::ItemStack>>,
    /// Every stack of the list a plugin left (empty when it set none).
    all: Vec<Option<composter_core::session::ItemStack>>,
    /// Whether the bridge returned a (possibly empty) replacement list.
    set: bool,
}

/// Calls `Bridge.onRich(kind, strs, nums, stackInts, stackStrs, output)`: events that carry
/// strings (written back), numbers (in/out) and at most one stack (in, and a replacement out).
/// The player UUID text (empty for a non-player) and the entity id (-1 for a player).
fn entity_ref_parts(entity: &composter_core::extension::EntityRef) -> (String, i32) {
    match entity {
        composter_core::extension::EntityRef::Player(u) => (u.to_string(), -1),
        composter_core::extension::EntityRef::Entity(id) => (String::new(), *id),
    }
}

fn rich_event(
    env: &mut Env<'_>,
    bridge: &Global<JClass<'static>>,
    kind: &str,
    strs: &[String],
    nums: &mut [f64],
    stack: Option<&composter_core::session::ItemStack>,
) -> Result<RichOut, JniError> {
    rich_event_stacks(env, bridge, kind, strs, nums, crate::codec::encode_stack(stack))
}

/// [`rich_event`] with a packed list of stacks; `RichOut::all` is the list the plugin left.
fn rich_event_stacks(
    env: &mut Env<'_>,
    bridge: &Global<JClass<'static>>,
    kind: &str,
    strs: &[String],
    nums: &mut [f64],
    packed: crate::codec::PackedStacks,
) -> Result<RichOut, JniError> {
    let kind = JString::from_str(env, kind)?;
    let str_array = string_array_from_owned(env, strs)?;
    let num_array = JDoubleArray::new(env, nums.len())?;
    num_array.set_region(env, 0, nums)?;
    let ints = int_array(env, &packed.ints)?;
    let stack_strs = string_array_from_owned(env, &packed.strs)?;
    let output = JObjectArray::<JObject>::new(env, 2, JObject::null())?;
    let flags = env
        .call_static_method(
            bridge,
            jni_str!("onRich"),
            jni_sig!((java.lang.String, java.lang.String[], jdouble[], jint[], java.lang.String[], java.lang.Object[]) -> jint),
            &[
                JValue::Object(&kind),
                JValue::Object(&str_array),
                JValue::Object(&num_array),
                JValue::Object(&ints),
                JValue::Object(&stack_strs),
                JValue::Object(&output),
            ],
        )?
        .i()?;
    num_array.get_region(env, 0, nums)?;
    let strs = natives::read_string_array(env, &str_array)?;
    let mut replacement = None;
    let mut all = Vec::new();
    let ints_object = output.get_element(env, 0)?;
    let set = !ints_object.is_null();
    if set {
        let strs_object = output.get_element(env, 1)?;
        let out_ints = JIntArray::cast_local(env, ints_object)?;
        let out_strs = JObjectArray::<JString>::cast_local(env, strs_object)?;
        let mut values = vec![0; out_ints.len(env)?];
        out_ints.get_region(env, 0, &mut values)?;
        let texts = natives::read_string_array(env, &out_strs)?;
        if let Ok(decoded) = crate::codec::decode_stacks(&values, &texts) {
            replacement = decoded.first().cloned();
            all = decoded;
        }
    }
    Ok(RichOut { flags, strs, stack: replacement, all, set })
}

/// Calls `Bridge.onEvent(kind, strs, nums)`: the events that carry plain numbers share one
/// entry point. `nums` is read back (the plugin may change it); returns the flags (negative
/// when the bridge did not handle the event).
fn generic_event(
    env: &mut Env<'_>,
    bridge: &Global<JClass<'static>>,
    kind: &str,
    strs: &[String],
    nums: &mut [f64],
) -> Result<i32, JniError> {
    let kind = JString::from_str(env, kind)?;
    let strs = string_array_from_owned(env, strs)?;
    let array = JDoubleArray::new(env, nums.len())?;
    array.set_region(env, 0, nums)?;
    let flags = env
        .call_static_method(
            bridge,
            jni_str!("onEvent"),
            jni_sig!((java.lang.String, java.lang.String[], jdouble[]) -> jint),
            &[
                JValue::Object(&kind),
                JValue::Object(&strs),
                JValue::Object(&array),
            ],
        )?
        .i()?;
    array.get_region(env, 0, nums)?;
    Ok(flags)
}
fn read_opt_string(
    env: &mut Env<'_>,
    array: &JObjectArray<'_, JString<'_>>,
    index: usize,
) -> Result<Option<String>, JniError> {
    let element = array.get_element(env, index)?;
    if element.is_null() {
        Ok(None)
    } else {
        Ok(Some(element.try_to_string(env)?))
    }
}
