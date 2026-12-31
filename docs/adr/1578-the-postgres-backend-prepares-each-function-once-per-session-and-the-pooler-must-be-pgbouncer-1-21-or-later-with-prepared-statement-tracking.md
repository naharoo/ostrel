# 1578. The Postgres Backend prepares each function once per session, and the pooler must be PgBouncer 1.21 or later with prepared-statement tracking

- Status: Accepted. Amends [1309](1309-the-postgres-backend-uses-typed-queries-so-that-no-session-holds-a-named-prepared-statement.md): a session may hold one named prepared statement for each function, and nothing else
- Date: 2026-12-30

## Context

[ADR 1309](1309-the-postgres-backend-uses-typed-queries-so-that-no-session-holds-a-named-prepared-statement.md) ran every statement through the unnamed statement, so no session held state a pooler could not follow. The server therefore parsed the function of each call on every call, and the work was measured (two functions called a second time parsed twice, wanted none). Naming the statements removes the Parse and leaves one prepared statement for each function in the session: the adapter calls 54 functions of its schema at layout 4, so 54 at most there. The count is written in prose and not asserted by a test, because the guarantee test exercises only some of the functions and could not see a fifty-fifth; a layout that adds or drops a function restates it here and in the guides.

The maintainer decided that PgBouncer 1.21 or later is a hard requirement of the Postgres Backend. Since 1.21 PgBouncer tracks the prepared statements of each client connection, whatever server session a transaction lands on, when `max_prepared_statements` is above zero.

## Decision

- The adapter prepares the statement of each function of its schema once per connection of its pool (the driver's statement cache of the connection, keyed by the text and the parameter types) and sends only Bind and Execute afterwards. The pipelined reads of a batch share the one prepared statement.
- A session holds exactly these prepared statements and no other state: `SET LOCAL` only, transaction-scoped advisory locks only, no temporary object, no `LISTEN` on a command connection, no statement prepared twice. The test that guards this (`nothing_the_backend_does_leaves_state_in_the_session_that_a_pooler_would_hand_on`) asserts that exact exception, and a second test plants each other kind of state and requires it to be reported.
- A pooler in front of a Postgres Backend is PgBouncer 1.21 or later in transaction mode with `max_prepared_statements` above zero. The conformance suite runs on `edoburu/pgbouncer:v1.25.1-p0` (PgBouncer 1.25.2) with `MAX_PREPARED_STATEMENTS=200`, as [ADR 1312](1312-the-pgbouncer-tests-use-the-edoburu-image-pinned-to-a-release.md) pinned it; nothing in the harness changes.

## Consequences

A call of a function the session already prepared sends no Parse. The first call of each function on a connection costs one more round trip (the Parse, Describe and Sync of its preparation), once per connection.

A deployment behind a pooler that does not track prepared statements (PgBouncer older than 1.21, or `max_prepared_statements` of zero, or another pooler) is unsupported: its calls fail with a missing or duplicated prepared statement. A deployment without a pooler is unaffected.

A node that stays up across a migration keeps working while a function it has prepared is dropped and recreated with the same signature and result columns, because the server revalidates a cached plan by name. A migration that changes the result type of such a function fails its calls with `cached plan must not change result type`, and an error never replaces a pooled connection (the pool recycles with `RecyclingMethod::Fast`), so those calls fail until the node restarts or the silence bound drops the connection. Behind PgBouncer a server session the node has not used yet prepares the statement afresh against the new definition, so only the connections that kept the old plan fail. A node refuses to start on a layout other than its own, so such a node was already outdated.

Behind PgBouncer, `max_prepared_statements` is a least-recently-used cap on the statements tracked for each server connection. A deployment needs at least 54 (at layout 4) for each deployment that shares the pooler's server connections; below that the Backend stays correct and silently parses again the statements the cap dropped.

## Alternatives considered

Keeping the unnamed statement: the Parse stays on every call, and nothing the maintainer required is bought.

A stateless way to skip the Parse (a server-side `EXECUTE` of a generic plan, or one prepared transaction per call): none was found that sends fewer messages than the named statement.
