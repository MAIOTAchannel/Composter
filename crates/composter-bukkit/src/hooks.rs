//! The callbacks that run on connection threads (`ConnectionHooks`): the async pre-login event and
//! the server list ping. They call into the JVM from threads other than the tick thread, as
//! CraftBukkit fires these events off the main thread, and cannot use the core.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

use jni::errors::Error as JniError;
use jni::objects::{JClass, JObject, JObjectArray, JString};
use jni::refs::Global;
use jni::{Env, JValue, JavaVM, jni_sig, jni_str};
use composter_core::extension::{
    ConnectionHooks, LoginAttempt, PreLoginDecision, PreLoginResult, ServerListPing,
};
use uuid::Uuid;

use crate::natives::{self, int_array, string_array};

/// How long a connection waits for the JVM to come up before the hooks give up (a server whose
/// plugin host cannot start answers `Unavailable` at once; this only guards a stuck boot).
const BOOT_WAIT: Duration = Duration::from_secs(120);

/// Result codes of `Bridge.onAsyncPreLogin` / `Bridge.onPlayerPreLogin`.
pub(crate) fn encode_result(result: PreLoginResult) -> i32 {
    match result {
        PreLoginResult::Allowed => 0,
        PreLoginResult::KickFull => 1,
        PreLoginResult::KickBanned => 2,
        PreLoginResult::KickWhitelist => 3,
        PreLoginResult::KickOther => 4,
    }
}

pub(crate) fn decode_result(code: i32) -> PreLoginResult {
    match code {
        1 => PreLoginResult::KickFull,
        2 => PreLoginResult::KickBanned,
        3 => PreLoginResult::KickWhitelist,
        4 => PreLoginResult::KickOther,
        _ => PreLoginResult::Allowed,
    }
}

/// What the hooks call into.
pub(crate) struct Target {
    pub(crate) vm: JavaVM,
    pub(crate) bridge: Global<JClass<'static>>,
}

enum State {
    /// The tick thread has not finished `on_start`.
    Booting,
    Ready(Target),
    /// There is no plugin host (it did not start): connections are not touched.
    Unavailable,
}

pub(crate) struct BukkitHooks {
    state: Mutex<State>,
    changed: Condvar,
}

impl BukkitHooks {
    pub(crate) fn new() -> Self {
        BukkitHooks {
            state: Mutex::new(State::Booting),
            changed: Condvar::new(),
        }
    }

    fn set(&self, state: State) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = state;
        self.changed.notify_all();
    }

    pub(crate) fn ready(&self, target: Target) {
        self.set(State::Ready(target));
    }

    pub(crate) fn unavailable(&self) {
        self.set(State::Unavailable);
    }

    /// Runs `call` with the JVM once the plugin host is up. `None`: it never will be.
    fn with_target<R>(&self, call: impl FnOnce(&Target) -> R) -> Option<R> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, State::Booting) {
            let (guard, timeout) = self
                .changed
                .wait_timeout_while(state, BOOT_WAIT, |s| matches!(s, State::Booting))
                .unwrap_or_else(|e| e.into_inner());
            state = guard;
            if timeout.timed_out() {
                tracing::warn!("the plugin host did not start in time; connection hooks are skipped");
                return None;
            }
        }
        match &*state {
            State::Ready(target) => {
                // Do not hold the lock while plugins run: connections must not queue up behind one.
                let vm = target.vm.clone();
                let bridge = vm
                    .attach_current_thread(|env| env.new_global_ref(&target.bridge))
                    .ok()?;
                drop(state);
                Some(call(&Target { vm, bridge }))
            }
            _ => None,
        }
    }
}

/// A plugin can edit a small, typed subset of spawn metadata. A new root
/// compound is never accepted as a replacement for the generator's NBT.
fn entity_delta(hex: &str, id: Option<&str>) -> Option<composter_nbt::Compound> {
    use composter_nbt::{Limits, Tag};
    // Up to 1024 tags of 256 UTF-16 units, plus names and byte flags.
    const MAX: usize = 1024 * 1024;
    if hex.len() > 2 * MAX {
        return None;
    }
    let bytes = crate::codec::from_hex(hex)?;
    let mut rest = bytes.as_slice();
    let Tag::Compound(delta) = composter_nbt::read_network(
        &mut rest, Limits { max_depth: 4, max_bytes: MAX },
    ).ok()? else { return None };
    if !rest.is_empty() || delta.is_empty() {
        return None;
    }
    let max_health = match id {
        Some("minecraft:cow" | "minecraft:pig") => 10.0,
        Some("minecraft:chicken") => 4.0,
        _ => 0.0,
    };
    for (name, value) in &delta.0 {
        match (name.as_str(), value) {
            ("Age", Tag::Int(-24000..=6000)) if max_health > 0.0 => {}
            ("Health", Tag::Float(v)) if *v > 0.0 && *v <= max_health => {}
            ("CustomName", Tag::String(text)) if text.encode_utf16().count() <= 256 => {}
            ("variant", Tag::String(name)) if matches!(name.as_str(),
                "minecraft:temperate" | "minecraft:warm" | "minecraft:cold") => {}
            ("Tags", Tag::List(tags)) if tags.len() <= 1024 && tags.iter().all(|item|
                item.as_str().is_some_and(|s| s.encode_utf16().count() <= 256)) => {}
            ("CustomNameVisible" | "Glowing" | "Silent" | "Invulnerable" | "NoAI"
                | "NoGravity" | "PersistenceRequired" | "CanPickUpLoot", Tag::Byte(0 | 1)) => {}
            _ => return None,
        }
    }
    Some(delta)
}

#[test]
fn structure_entity_edits_only_accept_bounded_metadata() {
    use composter_nbt::{Compound, Tag};
    let encode = |data| {
        let mut bytes = Vec::new();
        composter_nbt::write_network(&Tag::Compound(data), &mut bytes).unwrap();
        crate::codec::to_hex(&bytes)
    };
    let cow = Some("minecraft:cow");
    let update = Compound::new().with("Age", -24000i32).with("Health", 4.5f32);
    assert_eq!(entity_delta(&encode(update.clone()), cow), Some(update.clone()));
    assert!(entity_delta(&encode(update.clone()), Some("minecraft:chicken")).is_none());
    assert!(entity_delta(&encode(update.clone()), Some("minecraft:villager")).is_none());
    assert!(entity_delta(&encode(update.clone().with("Age", 6001i32)), cow).is_none());
    assert!(entity_delta(&encode(update.with("Health", f32::NAN)), cow).is_none());
    let entity_delta = |input: &str| entity_delta(input, None);
    let good = Compound::new().with("CustomName", "Test").with("Silent", Tag::Byte(1));
    assert_eq!(entity_delta(&encode(good.clone())), Some(good.clone()));
    assert!(entity_delta(&encode(good.clone().with("UUID", Tag::IntArray(vec![1; 4])))).is_none());
    assert!(entity_delta(&encode(good.clone().with("Silent", Tag::Int(1)))).is_none());
    assert!(entity_delta(&encode(good.clone().with("CustomName", Tag::String("a".repeat(257))))).is_none());
    assert!(entity_delta(&encode(good.clone().with("Tags", Tag::List(vec![Tag::Int(4)])))).is_none());
    assert!(entity_delta(&format!("{}00", encode(good))).is_none());
}

fn template_additions(hex: &str, chunk: (i32, i32), min_y: i32, height: i32) -> Option<Vec<composter_world::TemplateMob>> {
    use composter_nbt::{Tag, Limits};
    let limits = Limits { max_depth: 8, ..Limits::default() };
    if hex.len() > 2 * limits.max_bytes { return None; }
    let bytes = crate::codec::from_hex(hex)?;
    let mut rest = bytes.as_slice();
    let Tag::Compound(root) = composter_nbt::read_network(&mut rest, limits).ok()? else { return None };
    let Tag::List(rows) = root.get("mobs")? else { return None };
    if !rest.is_empty() || root.len() != 1 || rows.len() > composter_world::TemplateMob::LIMIT { return None; }
    let target = composter_world::ChunkPos { x: chunk.0, z: chunk.1 };
    rows.iter().map(|r| composter_world::TemplateMob::new(r.as_compound()?.clone(), target, min_y, height)).collect()
}

fn tile_snapshot(region: &composter_world::StructureRegion<'_>) -> Option<String> {
    if region.tiles.is_empty() {
        return None;
    }
    let mut root = composter_nbt::Compound::new();
    for (index, tile) in region.tiles.iter() {
        if *index < region.states.len() {
            root.insert(index.to_string(), composter_nbt::Tag::Compound(tile.clone()));
        }
    }
    let mut bytes = Vec::new();
    composter_nbt::write_network(&composter_nbt::Tag::Compound(root), &mut bytes).ok()?;
    (bytes.len() <= composter_nbt::Limits::default().max_bytes).then(|| crate::codec::to_hex(&bytes))
}

fn tile_updates(
    hex: &str,
    column: &[i32],
    chunk: (i32, i32),
    min_y: i32,
) -> Option<Vec<(usize, composter_nbt::Compound)>> {
    use composter_nbt::{Limits, Tag};
    let limits = Limits { max_depth: 64, ..Limits::default() };
    if hex.len() > 2 * limits.max_bytes {
        return None;
    }
    let bytes = crate::codec::from_hex(hex)?;
    let mut rest = bytes.as_slice();
    let Tag::Compound(delta) = composter_nbt::read_network(&mut rest, limits).ok()? else { return None };
    if !rest.is_empty() {
        return None;
    }
    let mut updates = Vec::new();
    for (key, value) in delta.0 {
        let index = key.parse::<usize>().ok()?;
        let state = u16::try_from(*column.get(index)?).ok()?;
        let Tag::Compound(mut tile) = value else { return None };
        let id = tile.get_str("id")?;
        if !matches!(
            id,
            "minecraft:chest"
                | "minecraft:trapped_chest"
                | "minecraft:barrel"
                | "minecraft:dispenser"
                | "minecraft:dropper"
                | "minecraft:hopper"
        ) || composter_data::blocks::block_entity_type(composter_world::BlockState(state.into())) != Some(id)
        {
            return None;
        }
        // The index is authoritative. Ignore any coordinates the template carried.
        tile.insert("x", chunk.0 * 16 + (index & 15) as i32);
        tile.insert("y", min_y + (index >> 8) as i32);
        tile.insert("z", chunk.1 * 16 + ((index >> 4) & 15) as i32);
        updates.push((index, tile));
    }
    Some(updates)
}

#[test]
fn structure_tile_updates_require_matching_container_and_rebase_coordinates() {
    use composter_nbt::{Compound, Tag};
    let encode = |key: &str, id: &str| {
        let tile = Compound::new().with("id", id).with("x", i32::MAX).with("y", -900i32);
        let root = Compound::new().with(key, Tag::Compound(tile));
        let mut bytes = Vec::new();
        composter_nbt::write_network(&Tag::Compound(root), &mut bytes).unwrap();
        crate::codec::to_hex(&bytes)
    };
    for id in [
        "minecraft:chest",
        "minecraft:trapped_chest",
        "minecraft:barrel",
        "minecraft:dispenser",
        "minecraft:dropper",
        "minecraft:hopper",
    ] {
        let column = vec![composter_data::blocks::default_state(id).unwrap().0 as i32; 512];
        let apply = |key: &str, kind: &str| tile_updates(&encode(key, kind), &column, (-1, 2), -64);
        let updated = apply("511", id).unwrap();
        assert_eq!(updated[0].0, 511);
        assert_eq!(updated[0].1.get_i32("x"), Some(-1));
        assert_eq!(updated[0].1.get_i32("y"), Some(-63));
        assert_eq!(updated[0].1.get_i32("z"), Some(47));
        assert!(apply("512", id).is_none());
        assert!(apply("-1", id).is_none());
        assert!(apply("0", "minecraft:furnace").is_none());
        let other = if id == "minecraft:chest" { "minecraft:barrel" } else { "minecraft:chest" };
        assert!(apply("0", other).is_none());
    }
}

impl composter_world::StructureHooks for BukkitHooks {
    fn allow_spawn(&self, site: composter_world::StructureSite<'_>) -> bool {
        let outcome = self.with_target(|target| {
            target.vm.attach_current_thread(|env| -> Result<i32, JniError> {
                let name = JString::from_str(env, site.id)?;
                let bounds = int_array(env, &site.bounds)?;
                env.call_static_method(
                    &target.bridge,
                    jni_str!("onStructureSpawn"),
                    jni_sig!((jint, java.lang.String, jint, jint, jint[]) -> jint),
                    &[JValue::Int(site.dimension.index() as i32), JValue::Object(&name),
                      JValue::Int(site.chunk.0), JValue::Int(site.chunk.1), JValue::Object(&bounds)],
                )?.i()
            })
        });
        match outcome {
            Some(Ok(1)) => false,
            Some(Err(error)) => {
                tracing::error!("structure spawn event failed: {error}");
                true
            }
            _ => true,
        }
    }

    fn observes_generation(&self) -> bool {
        let outcome = self.with_target(|target| {
            target.vm.attach_current_thread(|env| -> Result<bool, JniError> {
                env.call_static_method(
                    &target.bridge, jni_str!("hasStructureGenerationListeners"), jni_sig!(() -> jboolean), &[],
                )?.z()
            })
        });
        matches!(outcome, Some(Ok(true)))
    }

    fn transform(
        &self,
        site: composter_world::StructureSite<'_>,
        command: bool,
        blocks: &mut [composter_world::StructureWrite],
        entities: &mut [composter_nbt::Compound],
        region: composter_world::StructureRegion<'_>,
    ) -> Vec<usize> {
        let mut rejected = vec![0; entities.len()];
        let outcome = self.with_target(|target| {
            target.vm.attach_current_thread(|env| -> Result<(), JniError> {
                let name = JString::from_str(env, site.id)?;
                let bounds = int_array(env, &site.bounds)?;
                let mut words = Vec::with_capacity(5 * blocks.len());
                for block in blocks.iter() {
                    let (x, y, z) = block.pos;
                    words.extend([x, y, z, i32::from(block.previous), i32::from(block.state)]);
                }
                let io = int_array(env, &words)?;
                let encoded: Vec<_> = entities.iter().map(|entity| {
                    let mut bytes = Vec::new();
                    match composter_nbt::write_network(&composter_nbt::Tag::Compound(entity.clone()), &mut bytes) {
                        Ok(()) => crate::codec::to_hex(&bytes),
                        Err(_) => String::new(),
                    }
                }).collect();
                let nbt = natives::string_array_from_owned(env, &encoded)?;
                let vetoes = int_array(env, &rejected)?;
                let mut column: Vec<i32> = region.states.iter().copied().map(i32::from).collect();
                let terrain = int_array(env, &column)?;
                let mut cells: Vec<_> = region.biomes.iter().copied().map(i32::from).collect();
                let biomes = int_array(env, &cells)?;
                let biome_names = natives::string_array_from_owned(env, region.biome_names)?;
                let snapshot = tile_snapshot(&region);
                // Shared attachments: input tiles, output tiles, new nested template mobs.
                let tiles = string_array(env, &[snapshot.as_deref(), None, None])?;
                let changed = env.call_static_method(
                    &target.bridge,
                    jni_str!("onStructureGenerate"),
                    jni_sig!((jint, java.lang.String, jint, jint, jint[], jboolean, jint[], java.lang.String[], jint[], jint, jint[], java.lang.String[], jint[], java.lang.String[]) -> jint),
                    &[JValue::Int(site.dimension.index() as i32), JValue::Object(&name),
                      JValue::Int(site.chunk.0), JValue::Int(site.chunk.1), JValue::Object(&bounds),
                      JValue::Bool(command), JValue::Object(&io), JValue::Object(&nbt), JValue::Object(&vetoes),
                      JValue::Int(region.min_y), JValue::Object(&terrain), JValue::Object(&tiles),
                      JValue::Object(&biomes), JValue::Object(&biome_names)],
                )?.i()?;
                if changed > 0 {
                    terrain.get_region(env, 0, &mut column)?;
                    biomes.get_region(env, 0, &mut cells)?;
                    if cells.iter().zip(region.biomes.iter()).any(|(&id, &old)| {
                        id != i32::from(old) && (id < 0 || id >= i32::from(u16::MAX)
                            || id as usize >= region.biome_names.len())
                    }) {
                        return Ok(());
                    }
                    io.get_region(env, 0, &mut words)?;
                    let mut actions = vec![0; entities.len()];
                    vetoes.get_region(env, 0, &mut actions)?;
                    // Read the complete result before committing any JNI writes.
                    // A failed callback or array read must not partially edit a placement.
                    let mut patches = Vec::new();
                    for (i, action) in actions.iter().enumerate() {
                        if *action == 2 && let Some(hex) = read_text(env, &nbt, i)?
                            && let Some(delta) = entity_delta(&hex, entities[i].get_str("id"))
                        {
                            patches.push((i, delta));
                        }
                    }
                    let additions = if let Some(hex) = read_text(env, &tiles, 2)? {
                        let Some(rows) = template_additions(&hex, site.chunk, region.min_y, (column.len() / 256) as i32) else {
                            return Ok(());
                        };
                        rows
                    } else { Vec::new() };
                    if let Some(hex) = read_text(env, &tiles, 1)? {
                        let Some(updates) = tile_updates(&hex, &column, site.chunk, region.min_y) else {
                            return Ok(());
                        };
                        region.tiles.extend(updates);
                    }
                    region.additions.extend(additions);
                    for (cell, value) in region.biomes.iter_mut().zip(cells) {
                        *cell = value as u16;
                    }
                    rejected = actions;
                    for (i, patch) in patches {
                        for (name, value) in patch.0 {
                            if name == "variant" && !matches!(entities[i].get_str("id"),
                                Some("minecraft:cow" | "minecraft:pig" | "minecraft:chicken"))
                            {
                                continue;
                            }
                            if name == "CustomName" && value.as_str() == Some("") {
                                entities[i].0.remove(&name);
                            } else {
                                entities[i].insert(name, value);
                            }
                        }
                    }
                    for (state, value) in region.states.iter_mut().zip(column) {
                        if let Ok(valid) = u16::try_from(value)
                            && u32::from(valid) < composter_data::blocks::STATE_COUNT
                        {
                            *state = valid;
                        }
                    }
                    for (block, row) in blocks.iter_mut().zip(words.as_chunks::<5>().0.iter()) {
                        if let Ok(state) = u16::try_from(row[4])
                            && u32::from(state) < composter_data::blocks::STATE_COUNT
                        {
                            block.state = state;
                        }
                    }
                }
                Ok(())
            })
        });
        if let Some(Err(error)) = outcome {
            tracing::error!("structure generation event failed: {error}");
        }
        rejected.iter().enumerate().filter_map(|(i, &flag)| (flag == 1).then_some(i)).collect()
    }
}

impl ConnectionHooks for BukkitHooks {
    fn async_pre_login(&self, attempt: &LoginAttempt) -> PreLoginDecision {
        let outcome = self.with_target(|target| {
            target.vm.attach_current_thread(|env| -> Result<PreLoginDecision, JniError> {
                let uuid = JString::from_str(env, attempt.uuid.to_string())?;
                let name = JString::from_str(env, &attempt.name)?;
                let address = JString::from_str(
                    env,
                    attempt.address.map(|a| a.to_string()).unwrap_or_default(),
                )?;
                let io = string_array(env, &[None])?;
                let code = env
                    .call_static_method(
                        &target.bridge,
                        jni_str!("onAsyncPreLogin"),
                        jni_sig!((java.lang.String, java.lang.String, java.lang.String, java.lang.String[]) -> jint),
                        &[
                            JValue::Object(&uuid),
                            JValue::Object(&name),
                            JValue::Object(&address),
                            JValue::Object(&io),
                        ],
                    )?
                    .i()?;
                if code <= 0 {
                    return Ok(PreLoginDecision::default());
                }
                Ok(PreLoginDecision {
                    result: decode_result(code),
                    message: read_text(env, &io, 0)?.unwrap_or_default(),
                })
            })
        });
        match outcome {
            Some(Ok(decision)) => decision,
            Some(Err(error)) => {
                tracing::error!("the async pre-login event failed: {error}");
                PreLoginDecision::default()
            }
            None => PreLoginDecision::default(),
        }
    }

    fn server_list_ping(&self, ping: &mut ServerListPing) {
        let outcome = self.with_target(|target| {
            target.vm.attach_current_thread(|env| -> Result<(), JniError> {
                let hostname = JString::from_str(env, &ping.hostname)?;
                let address = JString::from_str(env, ping.address.to_string())?;
                let nums = int_array(env, &[ping.max_players, ping.online_players])?;
                let io = string_array(env, &[Some(ping.motd.as_str())])?;
                let out = JObjectArray::<JObject>::new(env, 1, JObject::null())?;
                let flags = env
                    .call_static_method(
                        &target.bridge,
                        jni_str!("onServerListPing"),
                        jni_sig!((java.lang.String, java.lang.String, jint[], java.lang.String[], java.lang.Object[]) -> jint),
                        &[
                            JValue::Object(&hostname),
                            JValue::Object(&address),
                            JValue::Object(&nums),
                            JValue::Object(&io),
                            JValue::Object(&out),
                        ],
                    )?
                    .i()?;
                if flags < 0 {
                    return Ok(());
                }
                let mut values = [0; 2];
                nums.get_region(env, 0, &mut values)?;
                ping.max_players = values[0];
                ping.online_players = values[1];
                if let Some(motd) = read_text(env, &io, 0)? {
                    ping.motd = motd;
                }
                let pairs = out.get_element(env, 0)?;
                if !pairs.is_null() {
                    let pairs = JObjectArray::<JString>::cast_local(env, pairs)?;
                    let flat = natives::read_string_array(env, &pairs)?;
                    ping.players = flat
                        .as_chunks::<2>().0
                        .iter()
                        .filter_map(|pair| Some((Uuid::parse_str(&pair[0]).ok()?, pair[1].clone())))
                        .collect();
                }
                Ok(())
            })
        });
        if let Some(Err(error)) = outcome {
            tracing::error!("the server list ping event failed: {error}");
        }
    }
}

pub(crate) fn read_text(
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