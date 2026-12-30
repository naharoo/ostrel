//! A Redis implementation of the Backend port, for Redis OSS and Valkey, standalone or behind Sentinel.

mod admission;
mod attempt_progress;
mod audit;
mod backend;
mod call_listing;
mod call_record;
mod call_status;
mod cancellation;
mod claim;
mod closure_replies;
mod completion;
mod connection;
#[cfg(test)]
mod container_name;
#[cfg(test)]
mod container_name_test;
#[cfg(test)]
mod container_start;
#[cfg(test)]
mod container_start_test;
mod continuation;
mod contracts;
mod counts;
mod dedup;
mod deks;
mod dispatch;
mod dispatch_claim;
mod error;
mod eviction;
mod expiry;
mod group_limits;
mod keys;
mod layout;
mod membership;
mod moved;
mod nodes;
mod notifications;
mod outcomes;
#[cfg(test)]
mod published_port;
#[cfg(test)]
mod published_port_test;
mod quotas;
mod reply;
mod resolution;
mod sampler;
mod script_assembly;
mod scripts;
mod settings;
mod shard;
#[cfg(feature = "step-log")]
mod step_log;
mod stored_result;
mod streams;
mod sweeping;
#[cfg(test)]
mod test_support;
mod time;
mod tls;
mod ttl;
mod turns;
mod waiting;

pub use backend::RedisBackend;
pub use connection::name_ring_as_process_default_provider;

/// Whether this build of the crate has `test-clock` on, which a shipped binary never has.
pub const COMPILED_WITH_TEST_CLOCK: bool = cfg!(feature = "test-clock");
pub use error::{ConnectError, RedisBackendError, UnsupportedFeature};
pub use keys::{KeyPrefix, KeyPrefixError};
pub use settings::{RedisSettings, RedisTarget, SettingsError};
#[cfg(feature = "test-clock")]
pub use time::{install_process_clock, remove_process_clock};
pub use tls::{CertificateProblem, InvalidPem, RedisTls, ServerCheck, Transport};
