# 1308. The Postgres Backend pools its connections with deadpool-postgres

- Status: Accepted
- Date: 2026-12-24

## Context

The adapter runs every command on a pooled connection and must bound the wait for one, the creation of one and its recycling. The pool is a dependency the dependency policy must allow.

## Decision

`deadpool-postgres` 0.15.0 (MIT OR Apache-2.0, inside the `deny.toml` allow list) on the Tokio runtime. The wait, create and recycle timeouts equal the command timeout, and recycling is `Fast`: a connection is not probed with a query before it is handed out, so a pooler in front sees no extra statement; a connection that broke while idle fails the first command sent on it. A server error is classified by its SQLSTATE; a closed connection carries none and is classified by where it was lost: before any statement that changes data was sent (`BEGIN`, `SET LOCAL`) it is `NotExecuted`, and from the first write on it is `Ambiguous`. A server that went silent never applies its own `statement_timeout`, and a host that still acknowledges packets is invisible to TCP keepalive and the user timeout alike, so each command of a serving node (a call of a function, the database time, the layout version, a notice) is also bounded on the client, at twice the command timeout so that a server that is alive cancels the statement first and its own error is kept: a command that has not finished by then drops its connection from the pool and fails as `CommandUnanswered`, `Ambiguous` when it may have run and `NotExecuted` when it only reads. A migration holds one connection for many statements, so each of its statements is bounded the same way, at twice the command timeout: the server cancels any statement over the command timeout itself while it is alive, so the bound cannot cut short what the server would have let finish. A migration that finds the server silent drops its connection and fails `Ambiguous`; running it again is safe, as the layout change is one transaction and `migrate` is idempotent. A try that finds the server silent consumes twice the command timeout of the three-times-the-command-timeout retry budget of a node, so a silent server gets at most one retry. Connections also carry TCP keepalive (30 s idle, a probe every 10 s, three probes) and a user timeout of four command timeouts — anything above twice keeps the client's own silence bound the error that is reported first — and never under ten seconds, since at a tiny command timeout four of them sit under what two lost retransmits need on Linux's minimum retransmission timeout of 200 ms; the URL can set both. So the operating system closes the socket of a connection the pool dropped, or of a peer that vanished, within about a minute. A server process that is frozen but whose host still acknowledges packets keeps its sockets open until it is restarted; the pool size bounds them.

## Consequences

Pool sizing is the `pool_size` of the settings; `notifications.connections` is the number of `LISTEN` connections, which are not pooled. A pool that cannot give a connection within the command timeout is a NotExecuted error, as nothing ran.

## Alternatives considered

`bb8` and `r2d2`: no gain over deadpool for this adapter. A hand-written pool: more code to own for no benefit.
