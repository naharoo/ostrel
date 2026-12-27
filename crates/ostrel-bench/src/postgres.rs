//! What the benchmarks run on when the Backend is Postgres: the rows of the record, the server's configuration,
//! the benchmarks Postgres is not asked, and the schemas the in-process benchmarks write under.

use ostrel_backend_postgres::{SchemaName, SchemaNameError};
pub use ostrel_e2e::postgres::Durability;

/// The `postgresql.conf` the server of the local rig reads: the sizing of the 2 vCPU and 3 GiB of its container, and
/// the statistics the record may read.
pub const SERVER_CONFIG: &str = include_str!("../postgresql.conf");

pub(crate) const DECOMPOSITION: &str =
    "it counts what Redis ran and used, and what it would read from Postgres is not designed";

pub(crate) const REDIS_SCRIPTS: &str =
    "it counts the commands and the time of Redis scripts, which Postgres has none of";

/// The longest name of a schema Postgres takes.
const LONGEST_SCHEMA: usize = 63;
/// The hex digits of the id that tells one backend's schema from another's.
pub const SCHEMA_ID_LENGTH: usize = 12;
const LONGEST_BENCHMARK: usize = 14;
/// What a schema name keeps beside its prefix: the benchmark's name, an id and the underscore that joins them.
pub const LONGEST_PREFIX: usize = LONGEST_SCHEMA - 1 - SCHEMA_ID_LENGTH - LONGEST_BENCHMARK;

/// How the nodes of a row reach the server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Direct,
    /// Through `PgBouncer` in transaction pooling, with notifications off: the polling-only deployment.
    PgBouncer,
}

/// A name that is none of the values a flag takes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnknownSetting {
    #[error("`{0}` is not a route to Postgres the harness runs on: direct or pgbouncer")]
    Route(String),
    #[error("`{0}` is not a synchronous commit setting the harness runs on: on or off")]
    SynchronousCommit(String),
}

impl Route {
    /// The route `name` says.
    ///
    /// # Errors
    ///
    /// When `name` is neither `direct` nor `pgbouncer`.
    pub fn parse(name: &str) -> Result<Self, UnknownSetting> {
        match name {
            "direct" => Ok(Self::Direct),
            "pgbouncer" => Ok(Self::PgBouncer),
            _unknown => Err(UnknownSetting::Route(name.to_owned())),
        }
    }
}

/// The durability `synchronous_commit` of `setting` gives.
///
/// # Errors
///
/// When `setting` is neither `on` nor `off`.
pub fn durability_of(setting: &str) -> Result<Durability, UnknownSetting> {
    match setting {
        "on" => Ok(Durability::Durable),
        "off" => Ok(Durability::Asynchronous),
        _unknown => Err(UnknownSetting::SynchronousCommit(setting.to_owned())),
    }
}

/// A row of the record: how the nodes reach the server, and whether its commits wait for the disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PostgresRig {
    pub route: Route,
    pub durability: Durability,
}

/// Why a benchmark is not run on Postgres, if it is not.
#[must_use]
pub fn skipped(name: &str) -> Option<&'static str> {
    match name {
        "decomposition" => Some(DECOMPOSITION),
        "claim-cost" | "members-share" => Some(REDIS_SCRIPTS),
        _runs => None,
    }
}

/// Why a prefix gives no schema name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SchemaError {
    #[error("`{0}` is not the start of a schema name")]
    NotAnIdentifier(String),
    #[error("`{prefix}` is longer than {longest} bytes")]
    TooLong { prefix: String, longest: usize },
}

/// The schema of one benchmark's one Backend `id`: the prefix, the benchmark's name and the id.
///
/// # Errors
///
/// When the prefix is no start of a schema name, or leaves no room for the longest benchmark name and an id.
pub fn schema_of(prefix: &str, name: &str, id: &str) -> Result<SchemaName, SchemaError> {
    let not_an_identifier =
        |_refused: SchemaNameError| SchemaError::NotAnIdentifier(prefix.to_owned());
    SchemaName::new(prefix).map_err(not_an_identifier)?;
    if prefix.len() > LONGEST_PREFIX {
        return Err(SchemaError::TooLong {
            prefix: prefix.to_owned(),
            longest: LONGEST_PREFIX,
        });
    }
    SchemaName::new(&format!("{prefix}{}_{id}", name.replace('-', "_"))).map_err(not_an_identifier)
}

/// Whether `prefix` gives a schema name for every benchmark.
///
/// # Errors
///
/// As [`schema_of`].
pub fn check_prefix(prefix: &str) -> Result<(), SchemaError> {
    schema_of(
        prefix,
        &"x".repeat(LONGEST_BENCHMARK),
        &"0".repeat(SCHEMA_ID_LENGTH),
    )
    .map(drop)
}

#[cfg(test)]
#[path = "postgres_test.rs"]
mod postgres_test;
