//! Where the in-process benchmarks keep what they seed: under a prefix they are given, so that on a shared Backend
//! what the user is allowed (`~PREFIX*`) and what a reset unlinks (the keys under the prefix) is all of it.

use ostrel_e2e::postgres::PostgresStack;

/// Which Backend a keyspace is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackendKind {
    Redis,
    Postgres,
}

/// The Backend the in-process benchmarks call and the prefix every key they write begins with, or on Postgres the
/// prefix of every schema they create.
#[derive(Clone, Copy)]
pub(crate) struct Keyspace<'a> {
    pub(crate) url: &'a str,
    prefix: &'a str,
    pub(crate) kind: BackendKind,
    /// The Postgres the benchmark started, for the readings only that can give; none for a shared Backend.
    pub(crate) server: Option<&'a PostgresStack>,
}

/// What the local rig's Backend, which is its own and shared with nobody, keys its benchmarks under.
const LOCAL_PREFIX: &str = "bench-";

/// What a local Postgres names its benchmarks' schemas by.
const LOCAL_SCHEMA_PREFIX: &str = "bench_";

impl<'a> Keyspace<'a> {
    /// A Backend of the benchmark's own: any prefix will do.
    pub(crate) fn local(url: &'a str) -> Self {
        Self::under(url, LOCAL_PREFIX)
    }

    /// A shared Backend: everything is written under `prefix`.
    pub(crate) fn under(url: &'a str, prefix: &'a str) -> Self {
        Self {
            url,
            prefix,
            kind: BackendKind::Redis,
            server: None,
        }
    }

    /// A Postgres of the benchmark's own, which it reads its counters from: any prefix of schema names will do.
    pub(crate) fn local_postgres(stack: &'a PostgresStack) -> Self {
        Self {
            server: Some(stack),
            ..Self::postgres_under(stack.direct_url(), LOCAL_SCHEMA_PREFIX)
        }
    }

    /// A shared Postgres: every schema is created with a name that begins with `prefix`.
    pub(crate) fn postgres_under(url: &'a str, prefix: &'a str) -> Self {
        Self {
            url,
            prefix,
            kind: BackendKind::Postgres,
            server: None,
        }
    }

    /// The prefix of the schemas or keys of the keyspace.
    pub(crate) fn prefix(&self) -> &str {
        self.prefix
    }

    /// The key prefix of one benchmark's one Backend `id`: it begins with the prefix of the keyspace.
    pub(crate) fn key_prefix(&self, name: &str, id: &str) -> String {
        format!("{}{name}-{id}:", self.prefix)
    }
}

#[cfg(test)]
#[path = "keyspace_test.rs"]
mod keyspace_test;
