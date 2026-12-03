//! A Redis implementation of the storage backend port, for Redis OSS and Valkey, standalone or behind Sentinel.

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
