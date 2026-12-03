//! A Redis implementation of the Backend port, for Redis OSS and Valkey, standalone or behind Sentinel.

mod backend;
mod connection;
mod contracts;
mod error;
mod eviction;
mod expiry;
mod keys;
mod layout;
mod membership;
mod nodes;
mod notifications;
mod reply;
mod scripts;
mod settings;
#[cfg(test)]
mod test_support;
mod time;
mod ttl;

pub use backend::RedisBackend;
pub use error::{ConnectError, RedisBackendError};
pub use keys::{KeyPrefix, KeyPrefixError};
pub use layout::{LAYOUT_VERSION, LayoutCheckError, check_layout};
pub use settings::{RedisSettings, RedisTarget, SettingsError};
