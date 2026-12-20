# 1013. A responder ends a session the node opened and sent no Welcome in within the session open cap

- Status: Accepted
- Date: 2026-12-20

## Context

The Session loop of the TypeScript responder waited for the first frame of a session, the Welcome, with no bound, and ignored a shutdown while it waited. A node that accepts the stream and then says nothing held the responder for ever. The Rust responder (`carry` in `responder/session.rs`) waits the same way, so the Rust reference has the same hole. Every other wait of a session is bounded: silence ends it at the lease, drain by the registration timers, the settle at two seconds, the token fetch by its own timer.

## Decision

The wait for the Welcome is bounded by `bounds.sessionOpenCapMs` (10 s), under the wait `sdk-session-welcome`. Where it passes, the session ends as `broken` with kind `no_welcome` and the wait, described as "the node opened the session and sent no Welcome within 10s", and the responder reconnects through its ordinary backoff. Any error of another kind than the elapsed wait is a bug of the runtime and is thrown on as itself.

What would change it: a node whose Welcome is legitimately slower than the cap, which asks for a longer cap in `Bounds`, not for removing the bound.

## Consequences

A silent node costs the responder ten seconds and a reconnect, not its life. `ResponderDeps` takes a required `welcomeWaitMs`. The Rust responder should take the same bound; that is for the maintainer.

## Alternatives considered

- Bounding only through the lease: the lease is learnt from the Welcome, so there is none yet.
- A longer test timeout: it hides the hang and fixes nothing.
