//! Jukeboxes (`JukeboxBlock`, `JukeboxBlockEntity`, `JukeboxSongPlayer`).
//!
//! * A music disc used on an empty jukebox goes in (one item, creative keeps it), `has_record`
//!   turns on and its song starts: level event 1010 with the id of the song in the synchronised
//!   `minecraft:jukebox_song` registry (Bedrock plays the matching `record.*` sound).
//! * An empty-handed click on a jukebox with a disc pops the disc out above the block and
//!   stops the song (level event 1011).
//! * The song counts `ticks_since_song_started` and stops once it has run for its length plus
//!   one second (`JukeboxSong.hasFinished`); the disc stays in.
//! * The comparator reads the comparator output of the disc's song, playing or not.
//! * Breaking the block drops the disc and stops the song.

use composter_data::items;
use composter_world::{BlockEntity, BlockPos, BlockState, ItemStack, Jukebox};

use super::Game;
use super::blocks::ContainerFate;
use super::fluids::{property, with_property};
use super::jukebox_songs::SONGS;
use crate::session::{Hand, ViewUpdate};

pub(super) const JUKEBOX: &str = "minecraft:jukebox";

/// One row of the song table: name, comparator signal, seconds, sound event.
pub(super) type Song = (&'static str, u8, f32, &'static str);

/// The song of a `music_disc_*` item: its index in the registry and the table row.
pub(super) fn song_of(item: u32) -> Option<(usize, &'static Song)> {
    let name = items::name(item)?.strip_prefix("minecraft:music_disc_")?;
    SONGS.iter().enumerate().find(|(_, s)| s.0 == name)
}

/// `JukeboxSong.lengthInTicks`.
fn length_ticks(seconds: f32) -> i64 {
    (seconds * 20.0).ceil() as i64
}

/// `JukeboxSong.hasFinished`.
pub(super) fn finished(seconds: f32, ticks: i64) -> bool {
    ticks >= length_ticks(seconds) + 20
}

/// The comparator output of the jukebox at `pos`.
pub(super) fn comparator_signal(jukebox: &Jukebox) -> u8 {
    jukebox
        .record
        .as_ref()
        .and_then(|r| song_of(r.item))
        .map_or(0, |(_, s)| s.1)
}

impl Game {
    fn jukebox_at(&self, pos: BlockPos) -> Option<&Jukebox> {
        match self.chunks.entity(pos)? {
            BlockEntity::Jukebox(j) => Some(j),
            _ => None,
        }
    }

    fn record_event(&mut self, pos: BlockPos, playing: bool, song: usize) {
        self.allay_jukebox_event(pos, playing);
        let chunk = pos.chunk();
        let sound = SONGS[song].3.to_string();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::Record {
                    pos,
                    playing,
                    song: song as i32,
                    sound: sound.clone(),
                });
            }
        }
    }

    /// `JukeboxBlock.has_record` follows the item (`notifyItemChangedInJukebox`).
    fn set_has_record(&mut self, pos: BlockPos, state: BlockState, has: bool) {
        if let Some(next) = with_property(state, "has_record", if has { "true" } else { "false" })
            && next != state
        {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        }
    }

    /// `JukeboxBlockEntity.setTheItem` with a disc.
    fn jukebox_insert_disc(&mut self, pos: BlockPos, state: BlockState, disc: ItemStack) {
        let song = song_of(disc.item).map(|(index, _)| index);
        if let Some(BlockEntity::Jukebox(jukebox)) = self.chunks.entity_mut(pos) {
            jukebox.record = Some(disc);
            jukebox.ticks_since_started = song.map(|_| 0);
        }
        self.set_has_record(pos, state, true);
        if let Some(song) = song {
            self.chunks.tickers.insert(pos);
            self.record_event(pos, true, song);
        }
        self.notify_circuits(pos);
    }

    /// `JukeboxBlockEntity.popOutTheItem`: the disc flies out above the block.
    pub(super) fn jukebox_eject(&mut self, pos: BlockPos, state: BlockState) {
        let Some(jukebox) = self.jukebox_at(pos).cloned() else {
            return;
        };
        let Some(disc) = jukebox.record else {
            return;
        };
        let song = song_of(disc.item).map(|(index, _)| index);
        if let Some(BlockEntity::Jukebox(stored)) = self.chunks.entity_mut(pos) {
            *stored = Jukebox::default();
        }
        if jukebox.ticks_since_started.is_some()
            && let Some(song) = song
        {
            self.record_event(pos, false, song);
        }
        self.set_has_record(pos, state, false);
        let r = &mut self.rng;
        let position = composter_world::Position {
            x: f64::from(pos.x) + 0.5 + f64::from(r.next_f32() - 0.5) * 0.7,
            y: f64::from(pos.y) + 1.01,
            z: f64::from(pos.z) + 0.5 + f64::from(r.next_f32() - 0.5) * 0.7,
        };
        let velocity = crate::session::Velocity {
            x: f64::from(self.rng.next_f32() * 0.2 - 0.1),
            y: 0.2,
            z: f64::from(self.rng.next_f32() * 0.2 - 0.1),
        };
        self.spawn_item_raw(position, disc, velocity, super::items::BLOCK_DROP_DELAY);
        self.notify_circuits(pos);
    }

    /// A click on a jukebox. True when it is consumed (`JukeboxBlock.useItemOn` /
    /// `useWithoutItem`).
    pub(super) fn use_jukebox(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
        item: Option<u32>,
    ) -> bool {
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        if property(state, "has_record") == Some("true") {
            if hand == Hand::Main {
                self.jukebox_eject(pos, state);
                return true;
            }
            return false;
        }
        // Any `jukebox_playable` item; the items of this crate that carry one are the discs.
        let Some(disc) = item.filter(|item| song_of(*item).is_some()) else {
            return false;
        };
        self.jukebox_insert_disc(pos, state, ItemStack::new(disc, 1));
        self.consume_hand_item(i, hand);
        // `JukeboxPlayable.tryInsertIntoJukebox`.
        self.award_custom(i, "play_record", 1);
        true
    }

    /// `JukeboxBlockEntity.tick` for every loaded jukebox that plays a song.
    pub(super) fn tick_jukeboxes(&mut self) {
        let active: Vec<BlockPos> = self.chunks.tickers.iter().copied().collect();
        for pos in active {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            let Some(jukebox) = self.jukebox_at(pos).cloned() else {
                continue;
            };
            let Some(ticks) = jukebox.ticks_since_started else {
                self.chunks.tickers.remove(&pos);
                continue;
            };
            let Some((index, song)) = jukebox.record.as_ref().and_then(|r| song_of(r.item)) else {
                self.chunks.tickers.remove(&pos);
                continue;
            };
            if finished(song.2, ticks) {
                if let Some(BlockEntity::Jukebox(stored)) = self.chunks.entity_mut(pos) {
                    stored.ticks_since_started = None;
                }
                self.chunks.tickers.remove(&pos);
                self.record_event(pos, false, index);
                self.notify_circuits(pos);
            } else if let Some(BlockEntity::Jukebox(stored)) = self.chunks.entity_mut(pos) {
                stored.ticks_since_started = Some(ticks + 1);
            }
        }
    }

    /// The jukebox that was removed with its block stops its song (`setRemoved`).
    pub(super) fn jukebox_removed(&mut self, pos: BlockPos, jukebox: &Jukebox) {
        if jukebox.ticks_since_started.is_some()
            && let Some((index, _)) = jukebox.record.as_ref().and_then(|r| song_of(r.item))
        {
            self.record_event(pos, false, index);
        }
        self.chunks.tickers.remove(&pos);
    }

    #[cfg(test)]
    pub(super) fn jukebox_state(&self, pos: BlockPos) -> Option<Jukebox> {
        self.jukebox_at(pos).cloned()
    }
}
