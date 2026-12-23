# 1301. The Postgres config reads a plain schema name, and is an inert section until its adapter reads it

- Status: Accepted. The inert list entry left with the adapter's settings reader; `BackendOpenError::NotAvailable` stays until the composition root opens the Postgres Backend.
- Date: 2026-12-23

## Context

[§7](../spec/07-configuration.md) specifies `backend.postgres` and calls `schema` "a plain identifier" without saying which names are plain. The adapter qualifies every object with the schema, so a name that needs quoting, or that Postgres reserves, would be a refusal at the first connection instead of at `config check`.

The same section says a `notifications.url_env`, `url_file` or `connections` set beside `enabled: false` is a structural violation. `connections` has a default of 1, so a file that writes `connections: 1` beside `enabled: false` can only be told from one that writes nothing if the schema keeps whether the key was set.

Until the adapter crate and the composition root exist, nothing reads the section. The config crate guards that every key it accepts is read by some code, and lists the ones that are not in `INERT_SECTIONS`, so a node says so at start.

## Decision

- `backend.postgres.schema` is valid when it is not empty, has at most 63 bytes, begins with a lowercase ASCII letter or an underscore, holds only lowercase ASCII letters, digits and underscores, and does not begin with `pg_`, which Postgres reserves for its own schemas. An empty name is `Empty`; every other refusal is `InvalidIdentifier`, whose text states the rule. Reserved words such as `user` pass: the adapter quotes every identifier it writes.
- `notifications.connections` is kept as an `Option`, `None` being the default, and `PostgresNotificationsConfig::connections()` reads it with its default of 1. Set beside `enabled: false` it is `NotAllowed`, even when it equals the default, and then it is not also checked to be positive: one violation for a key. A set `notifications.url` beside `enabled: false` is `NotAllowed` at `backend.postgres.notifications.url`, the key the secret references name, as `backend.redis.url` does for Redis.
- A `postgres` section under any kind but postgres is `NotAllowed`, and a `redis` section under the postgres kind likewise, as `redis` under `memory` already was.
- The TLS settings are one type, `BackendTlsConfig` with `BackendClientCertConfig`, for both networked Backends, the old `Redis`-prefixed names being renamed in every caller.
- `backend.postgres` is an inert section until the adapter reads it: `config check` and the node warn `SECTION_INERT` for it, and `backend::open` refuses the postgres kind with `BackendOpenError::NotAvailable`. The change that makes the adapter read the section deletes the list entry and that error variant.

## Consequences

- A schema is refused at `config check` for what Postgres would refuse or for what would make a later quoting mistake, and a name an operator already wrote in capitals must be written in lowercase.
- The effective config of every cluster now renders `"postgres": null`, so the config hash of every config changes once.
- The stage that builds the adapter has two deletions to make, each guarded: the inert list entry (a test fails once the section has a reader) and `NotAvailable`.

## Alternatives considered

- Parsing `schema` into a newtype at deserialization, as `KeyPrefix` is. Rejected for now: a violation keeps the refusal beside the others of the section, and one run of `config check` reports all of them together.
- Leaving the section out of the inert list and listing its keys as read under other names. Rejected: that guard exists to catch a key nothing reads, and an entry there would claim a reader that does not exist.
