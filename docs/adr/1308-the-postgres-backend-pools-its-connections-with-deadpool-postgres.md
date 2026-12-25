# 1308. The Postgres Backend pools its connections with deadpool-postgres

- Status: Accepted
- Date: 2026-12-24

## Context

The adapter runs every command on a pooled connection and must bound the wait for one, the creation of one and its recycling. The pool is a dependency the dependency policy must allow.

## Decision

`deadpool-postgres` 0.15.0 (MIT OR Apache-2.0, inside the `deny.toml` allow list) on the Tokio runtime. The wait, create and recycle timeouts equal the command timeout, and recycling is `Fast`: a connection is not probed with a query before it is handed out, so a pooler in front sees no extra statement; a connection that broke while idle fails the first command sent on it. A server error is classified by its SQLSTATE; a closed connection carries none and is classified by where it was lost: before any statement that changes data was sent (`BEGIN`, `SET LOCAL`) it is `NotExecuted`, and from the first write on it is `Ambiguous`. A server that went silent never applies its own `statement_timeout`, and a host that still acknowledges packets is invisible to TCP keepalive and the user timeout alike, so each command of a serving node (a call of a function, the database time, the layout version, a notice) is also bounded on the client, at twice the command timeout so that a server that is alive cancels the statement first and its own error is kept: a command that has not finished by then drops its connection from the pool and fails as `CommandUnanswered`, `Ambiguous` when it may have run and `NotExecuted` when it only reads. A migration holds one connection for many statements, so each of its statements is bounded the same way, at twice the command timeout: the server cancels any statement over the command timeout itself while it is alive, so the bound cannot cut short what the server would have let finish. A migration that finds the server silent drops its connection and fails `Ambiguous`; running it again is safe, as the layout change is one transaction and `migrate` is idempotent. A try that finds the server silent costs twice the command timeout; a node makes at most three tries (`ADMIT_TRIES`), and no time window bounds them but the call deadline. Connections also carry TCP keepalive (30 s idle, a probe every 10 s, three probes) and a user timeout of four command timeouts — anything above twice keeps the client's own silence bound the error that is reported first — and never under ten seconds, since at a tiny command timeout four of them sit under what two lost retransmits need on Linux's minimum retransmission timeout of 200 ms; the URL can set both. So the operating system closes the socket of a connection the pool dropped, or of a peer that vanished, within about a minute. A server process that is frozen but whose host still acknowledges packets keeps its sockets open until it is restarted; the pool size bounds them.

## Consequences

Pool sizing is the `pool_size` of the settings; `notifications.connections` is the number of `LISTEN` connections, which are not pooled. A pool that cannot give a connection within the command timeout is a NotExecuted error, as nothing ran.

The socket options have edges an operator should know. "Unless the URL sets them" is read from the driver's parsed configuration, which leaves two holes: a URL that sets `keepalives_idle` to the driver's own default (two hours) is indistinguishable from one that set nothing and is overwritten, and a URL `tcp_user_timeout=0` cannot opt out of the user timeout, since the driver does not apply a zero. `tcp_user_timeout` is a Linux socket option; elsewhere only the keepalive probes and the client's own bound hold. Through PgBouncer, the keepalives and the user timeout cover only the socket between the node and the pooler: a dead Postgres behind a live PgBouncer is caught only by the client's bound of twice the command timeout. And after a real partition the server keeps the dead session's `pg_advisory_xact_lock` until its own keepalive notices the peer is gone (about two hours at Postgres defaults), so re-running `migrate` stays safe but not prompt: each re-run fails at the command timeout on the lock until the server lets it go.

## Alternatives considered

`bb8` and `r2d2`: no gain over deadpool for this adapter. A hand-written pool: more code to own for no benefit.
