use ostrel_backend::types::MAX_BACKEND_TIME_MICROS;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use crate::notices::{NOTICE_CHANNELS, notice_prefix};
use crate::schema::SchemaName;
use crate::time::TimeSource;

/// The SQL `migrate` runs, in order, in one transaction under the deployment's migration lock. Every part is
/// idempotent (`IF NOT EXISTS`, `CREATE OR REPLACE`), so running them all again on a schema that already has
/// them changes nothing. A part names its objects `{schema}.name`, which is replaced by the deployment's schema
/// quoted as an identifier, and never relies on `search_path`; `{max_time_micros}` is the end of the Backend time
/// range, and `{exchange_channel}`, `{exchange_request_stream}` and `{exchange_stream_request}` are the numbers of
/// the exchange patterns that have a stream; `{notice_prefix}` and `{notice_channels}` are the start of the names of
/// the Postgres channels that carry the deployment's notices and how many there are. A stage that adds objects
/// adds its file here.
const PARTS: &[&str] = &[
    include_str!("sql/meta.sql"),
    include_str!("sql/expiry.sql"),
    include_str!("sql/support.sql"),
    include_str!("sql/contracts.sql"),
    include_str!("sql/nodes.sql"),
    include_str!("sql/membership.sql"),
    include_str!("sql/sampler.sql"),
    include_str!("sql/calls.sql"),
    include_str!("sql/dispatch.sql"),
    include_str!("sql/claim.sql"),
    include_str!("sql/completion.sql"),
    include_str!("sql/listing.sql"),
    include_str!("sql/counts.sql"),
    include_str!("sql/expiring.sql"),
    include_str!("sql/results.sql"),
    include_str!("sql/streams.sql"),
    include_str!("sql/deks.sql"),
    include_str!("sql/audit.sql"),
];

/// The function that reads Backend time, for a Backend whose time comes from the database, and for one whose
/// time a test injects; only a build with `test-clock` can make the second.
const DATABASE_TIME: &str = include_str!("sql/time_database.sql");
#[cfg(feature = "test-clock")]
const INJECTED_TIME: &str = include_str!("sql/time_injected.sql");
/// What only a test of a Backend on an injected clock calls; no other deployment has it.
#[cfg(feature = "test-clock")]
const TEST_SUPPORT: &str = include_str!("sql/test_support.sql");

fn time_part(time: &TimeSource) -> &'static str {
    match time {
        TimeSource::Database => DATABASE_TIME,
        #[cfg(feature = "test-clock")]
        TimeSource::Injected(_) => INJECTED_TIME,
    }
}

/// Where the layout version is kept, in the meta table.
pub(crate) const LAYOUT_KEY: &str = "layout";

/// The key of the transaction-scoped advisory lock that serialises the migrations of one deployment, as SQL.
/// Deployments in one database never wait for each other.
pub(crate) fn lock_statement(schema: &SchemaName) -> String {
    format!(
        "SELECT pg_advisory_xact_lock(hashtextextended('ostrel.migrate:' || {}, 0))",
        schema.literal()
    )
}

/// Makes the schema if it does not exist. `CREATE SCHEMA IF NOT EXISTS` checks the privilege to create a schema
/// before it looks for one, which a role that owns its schema and nothing else lacks.
pub(crate) fn ensure_schema(schema: &SchemaName) -> String {
    format!(
        "DO $migrate$ BEGIN IF NOT EXISTS (SELECT FROM pg_namespace WHERE nspname = {}) THEN EXECUTE format('CREATE SCHEMA %I', {}); END IF; END $migrate$",
        schema.literal(),
        schema.literal()
    )
}

#[cfg(feature = "test-clock")]
fn test_support(time: &TimeSource) -> Option<&'static str> {
    match time {
        TimeSource::Database => None,
        TimeSource::Injected(_) => Some(TEST_SUPPORT),
    }
}

#[cfg(not(feature = "test-clock"))]
fn test_support(_time: &TimeSource) -> Option<&'static str> {
    None
}

/// Every part for `schema`, the meta table first and the function of Backend time second.
pub(crate) fn parts(schema: &SchemaName, time: &TimeSource) -> impl Iterator<Item = String> {
    let quoted = schema.quoted();
    let prefix = notice_prefix(schema);
    let (meta, rest) = PARTS.split_at(1);
    meta.iter()
        .copied()
        .chain([time_part(time)])
        .chain(rest.iter().copied())
        .chain(test_support(time))
        .map(move |part| {
            part.replace("{schema}", &quoted)
                .replace("{max_time_micros}", &MAX_BACKEND_TIME_MICROS.to_string())
                .replace("{notice_prefix}", &prefix)
                .replace("{notice_channels}", &NOTICE_CHANNELS.to_string())
                .replace(
                    "{exchange_channel}",
                    &(ExchangePattern::Channel as i32).to_string(),
                )
                .replace(
                    "{exchange_request_stream}",
                    &(ExchangePattern::RequestStream as i32).to_string(),
                )
                .replace(
                    "{exchange_stream_request}",
                    &(ExchangePattern::StreamRequest as i32).to_string(),
                )
        })
}

/// The statement that reads the layout version, and the one that records it.
pub(crate) fn read_layout(schema: &SchemaName) -> String {
    format!(
        "SELECT value FROM {}.meta WHERE key = '{LAYOUT_KEY}'",
        schema.quoted()
    )
}

pub(crate) fn record_layout(schema: &SchemaName, layout: u32) -> String {
    format!(
        "INSERT INTO {}.meta (key, value) VALUES ('{LAYOUT_KEY}', '{layout}') ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        schema.quoted()
    )
}

#[cfg(test)]
#[path = "migrations_test.rs"]
mod migrations_test;
