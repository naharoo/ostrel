//! Where the in-process benchmarks keep what they seed: under a prefix they are given, so that on a shared Backend
//! what the user is allowed (`~PREFIX*`) and what a reset unlinks (the keys under the prefix) is all of it.

/// The Backend the in-process benchmarks call and the prefix every key they write begins with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Keyspace<'a> {
    pub(crate) url: &'a str,
    prefix: &'a str,
}

/// What the local rig's Backend, which is its own and shared with nobody, keys its benchmarks under.
const LOCAL_PREFIX: &str = "bench-";

impl<'a> Keyspace<'a> {
    /// A Backend of the benchmark's own: any prefix will do.
    pub(crate) fn local(url: &'a str) -> Self {
        Self::under(url, LOCAL_PREFIX)
    }

    /// A shared Backend: everything is written under `prefix`.
    pub(crate) fn under(url: &'a str, prefix: &'a str) -> Self {
        Self { url, prefix }
    }

    /// The key prefix of one benchmark's one Backend `id`: it begins with the prefix of the keyspace.
    pub(crate) fn key_prefix(&self, name: &str, id: &str) -> String {
        format!("{}{name}-{id}:", self.prefix)
    }
}

#[cfg(test)]
#[path = "keyspace_test.rs"]
mod keyspace_test;
