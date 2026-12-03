//! A Redis implementation of the Backend port, for Redis OSS and Valkey, standalone or behind Sentinel.

mod admission;
mod backend;
mod call_record;
mod claim;
mod connection;
mod contracts;
mod dispatch;
mod error;
mod eviction;
mod expiry;
mod keys;
mod layout;
mod membership;
mod nodes;
mod notifications;
mod reply;
mod resolution;
mod scripts;
mod settings;
#[cfg(test)]
mod test_support;
mod time;
mod ttl;

pub use backend::RedisBackend;
pub use error::{ConnectError, RedisBackendError, UnsupportedFeature};
pub use keys::{KeyPrefix, KeyPrefixError};
pub use layout::{LAYOUT_VERSION, LayoutCheckError, check_layout};
pub use settings::{RedisSettings, RedisTarget, SettingsError};
