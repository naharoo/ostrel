use crate::schema::SchemaName;

/// The SQL `migrate` runs, in order, in one transaction under the deployment's migration lock. Every part is
/// idempotent (`IF NOT EXISTS`, `CREATE OR REPLACE`), so running them all again on a schema that already has
/// them changes nothing. A part names its objects `{schema}.name`, which is replaced by the deployment's schema
/// quoted as an identifier, and never relies on `search_path`. A stage that adds objects adds its file here.
const PARTS: &[&str] = &[include_str!("sql/meta.sql")];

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

/// Every part, for `schema`.
pub(crate) fn parts(schema: &SchemaName) -> impl Iterator<Item = String> {
    let quoted = schema.quoted();
    PARTS
        .iter()
        .map(move |part| part.replace("{schema}", &quoted))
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
