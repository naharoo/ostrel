//! A Redis implementation of the Backend port, for Redis OSS and Valkey, standalone or behind Sentinel.

mod backend;
mod connection;
mod error;
mod eviction;
mod keys;
mod layout;
mod scripts;
mod settings;
#[cfg(test)]
mod test_support;
mod time;

pub use backend::RedisBackend;
pub use error::{ConnectError, RedisBackendError};
pub use keys::{KeyPrefix, KeyPrefixError};
pub use layout::{LAYOUT_VERSION, LayoutCheckError, check_layout};
pub use settings::{RedisSettings, RedisTarget, SettingsError};
