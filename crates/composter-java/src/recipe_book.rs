//! Java recipe-book packets, with display entries encoded by the pinned game codecs.

use composter_java_protocol::codec::{Decode, DecodeResult, Encode, EncodeResult, Reader, WriteExt};
use composter_java_protocol::generated::packet_ids::play::clientbound;
use composter_java_protocol::packets::{Direction, Packet, State};

use crate::conn::{Conn, ConnError};

struct RecipePacket<const ID: i32>(Vec<u8>);

impl<const ID: i32> Packet for RecipePacket<ID> {
    const ID: i32 = ID;
    const STATE: State = State::Play;
    const DIRECTION: Direction = Direction::Clientbound;
}

impl<const ID: i32> Encode for RecipePacket<ID> {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.extend_from_slice(&self.0);
        Ok(())
    }
}

impl<const ID: i32> Decode for RecipePacket<ID> {
    fn decode(reader: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(Self(reader.take(reader.remaining())?.to_vec()))
    }
}

/// The `UPDATE_RECIPES` packet: the item sets and the stonecutter list as the recipes stand now.
pub(crate) fn queue_update(conn: &mut Conn) -> Result<(), ConnError> {
    conn.queue(&RecipePacket::<{ clientbound::UPDATE_RECIPES }>(
        composter_data::recipe_book::update_recipes().into_owned(),
    ))
}

pub(crate) fn queue_add(
    conn: &mut Conn,
    recipes: &[(String, bool)],
    initial: bool,
) -> Result<(), ConnError> {
    if initial {
        queue_update(conn)?;
    }
    let displays: Vec<_> = recipes
        .iter()
        .filter_map(|(name, highlighted)| {
            composter_data::recipe_book::displays(name).map(|entries| (entries, *highlighted))
        })
        .flat_map(|(entries, highlighted)| entries.into_iter().map(move |entry| (entry, highlighted)))
        .collect();
    let mut payload = Vec::new();
    payload.put_varint(displays.len() as i32);
    for ((_, display), highlighted) in displays {
        payload.extend_from_slice(&display);
        // Vanilla recipe discovery marks new entries for the next book open.
        payload.put_u8(if highlighted { 2 } else { 0 });
    }
    payload.put_bool(initial);
    conn.queue(&RecipePacket::<{ clientbound::RECIPE_BOOK_ADD }>(payload))
}

/// Forgets recipe book displays by id (recipes that are gone from the tables have no name to look up).
pub(crate) fn queue_remove_displays(conn: &mut Conn, ids: &[u32]) -> Result<(), ConnError> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut payload = Vec::new();
    payload.put_varint(ids.len() as i32);
    for id in ids {
        payload.put_varint(*id as i32);
    }
    conn.queue(&RecipePacket::<{ clientbound::RECIPE_BOOK_REMOVE }>(payload))
}

pub(crate) fn queue_remove(conn: &mut Conn, recipes: &[String]) -> Result<(), ConnError> {
    let displays: Vec<_> = recipes
        .iter()
        .filter_map(|name| composter_data::recipe_book::displays(name))
        .flatten()
        .collect();
    let mut payload = Vec::new();
    payload.put_varint(displays.len() as i32);
    for (id, _) in displays {
        payload.put_varint(id as i32);
    }
    conn.queue(&RecipePacket::<{ clientbound::RECIPE_BOOK_REMOVE }>(
        payload,
    ))
}