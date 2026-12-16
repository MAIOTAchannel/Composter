use crate::{Chunk, ChunkPos};

/// Failure of a [`ChunkStorage`] operation. A failure concerns one chunk (or one
/// file); the storage stays usable for other chunks.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("I/O error ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    /// The stored bytes cannot be decoded. `pos` is the chunk concerned, if known.
    #[error("corrupt data{}: {detail}", fmt_pos(*.pos))]
    Corrupt {
        pos: Option<ChunkPos>,
        detail: String,
    },
    /// Valid data this storage does not support (for example a compression scheme).
    #[error("unsupported data{}: {detail}", fmt_pos(*.pos))]
    Unsupported {
        pos: Option<ChunkPos>,
        detail: String,
    },
}

fn fmt_pos(pos: Option<ChunkPos>) -> String {
    pos.map_or_else(String::new, |p| format!(" in chunk ({}, {})", p.x, p.z))
}

impl StorageError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    pub fn corrupt(pos: Option<ChunkPos>, detail: impl Into<String>) -> Self {
        Self::Corrupt {
            pos,
            detail: detail.into(),
        }
    }

    pub fn unsupported(pos: Option<ChunkPos>, detail: impl Into<String>) -> Self {
        Self::Unsupported {
            pos,
            detail: detail.into(),
        }
    }
}

/// Persistent chunk storage of one dimension.
pub trait ChunkStorage: Send {
    /// `Ok(None)` when the chunk has never been saved.
    fn load(&mut self, pos: ChunkPos) -> Result<Option<Chunk>, StorageError>;
    fn save(&mut self, chunk: &Chunk) -> Result<(), StorageError>;
    /// Makes everything saved so far durable.
    fn flush(&mut self) -> Result<(), StorageError>;
    /// Persistent force tickets of this dimension, excluding temporary plugin references.
    fn forced_chunks(&mut self) -> Result<Vec<ChunkPos>, StorageError> {
        Ok(Vec::new())
    }
    fn save_forced_chunks(&mut self, _positions: &[ChunkPos]) -> Result<(), StorageError> {
        Ok(())
    }
    /// The persisted nether portal point-of-interest index (portal blocks by chunk), read once at
    /// startup so the portal search finds portals in chunks that were never loaded this run.
    fn portal_index(&mut self) -> Vec<(ChunkPos, Vec<crate::BlockPos>)> {
        Vec::new()
    }
}

/// Storage that never has anything and discards every save.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullStorage;

impl ChunkStorage for NullStorage {
    fn load(&mut self, _pos: ChunkPos) -> Result<Option<Chunk>, StorageError> {
        Ok(None)
    }

    fn save(&mut self, _chunk: &Chunk) -> Result<(), StorageError> {
        Ok(())
    }

    fn flush(&mut self) -> Result<(), StorageError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_storage_forgets_everything() {
        let pos = ChunkPos { x: 1, z: -2 };
        let mut s = NullStorage;
        s.save(&Chunk::new(pos, "minecraft:plains")).unwrap();
        s.flush().unwrap();
        assert!(s.load(pos).unwrap().is_none());
        let e = StorageError::corrupt(Some(pos), "bad");
        assert_eq!(e.to_string(), "corrupt data in chunk (1, -2): bad");
    }
}
