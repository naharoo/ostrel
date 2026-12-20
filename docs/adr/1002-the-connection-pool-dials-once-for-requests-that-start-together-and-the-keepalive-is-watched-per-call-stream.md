# 1002. The connection pool dials once for requests that start together, and the keepalive is watched per call stream

- Status: Accepted
- Date: 2026-12-19

## Context

A caller may start many calls at once on a cold connection, and a gateway tells each accepted call how often it sends a keepalive. Dialling per call wastes connections and makes a refusal of the dial a refusal of every call separately. Watching the connection for silence would hide the one call whose stream stopped carrying frames while the connection stayed up.

## Decision

`Pool.connection()` keeps one shared connection and one dial in progress: requests that start together wait for the same dial and take its failure together; a connection that closed or is going away is replaced by the next request. A request that must not use the connection that just failed asks for a fresh one, which is a second dial and counts toward none of the submissions of a keyed call. A failure gives up the connection by its generation, so a request that failed on an old connection never closes a newer one.

The keepalive is watched per call stream: a stream that carries no frame other than a keepalive within three intervals of the interval its call was accepted with (a default until then) is broken, and the call is followed by an attach. The silence is the `keepaliveSilence` wait.

## Consequences

One connection serves a caller's calls; its failure is seen by each call stream through that stream, so each call takes its own decision to attach again. A node that stops answering on one stream is found by that stream alone.
