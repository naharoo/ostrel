//! An in-memory implementation of the Backend port, for `ostrel dev`, tests and SDK test kits. All state
//! lives in one process, so it serves a single node and is lost on restart.

mod backend;
mod error;
mod state;

pub use backend::MemoryBackend;
pub use error::{MemoryBackendError, UnsupportedFeature};

#[cfg(test)]
#[path = "sharded_test.rs"]
mod sharded_test;

#[cfg(test)]
#[path = "sharded_fanout_test.rs"]
mod sharded_fanout_test;

#[cfg(test)]
#[path = "sharded_group_limits_test.rs"]
mod sharded_group_limits_test;

#[cfg(test)]
#[path = "sharded_races_test.rs"]
mod sharded_races_test;

#[cfg(test)]
#[path = "sharded_deletion_races_test.rs"]
mod sharded_deletion_races_test;

#[cfg(test)]
#[path = "sharded_replay_test.rs"]
mod sharded_replay_test;

#[cfg(test)]
#[path = "sharded_anchor_test.rs"]
mod sharded_anchor_test;
