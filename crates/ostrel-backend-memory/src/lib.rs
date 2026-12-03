//! An in-memory implementation of the storage backend port, for `ostrel dev`, tests and SDK test kits. All state
//! lives in one process, so it serves a single node and is lost on restart.

mod backend;
mod error;
mod state;

pub use backend::MemoryBackend;
pub use error::MemoryBackendError;
