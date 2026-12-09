# 0191. Storing span ids needs no new layout version, and a record without them reads none

- Status: Accepted
- Date: 2026-12-09

## Context

The rule of the port ([§19.3](../spec/19-backend-abstraction.md) and [Appendix D](../spec/d-redis-key-schema.md), `check_layout` in `ostrel-backend`) is that a layout change provides forward migrations and keeps nodes of layout N−1 working during a rollout, or makes a node refuse to start with a clear message. [0190](0190-span-ids-are-stored-on-the-call-and-on-each-attempt-the-node-draws-them-and-the-backend-keeps-the-first.md) stores a span id on each call and each attempt. The Redis adapter holds a call as a hash and each attempt as a JSON field of it. [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) decided the same question for the owning client of a registration.

## Decision

- **`LAYOUT_VERSION` stays `1` and no migration is written.** The call hash gains a `span` field and each attempt's JSON a `span` key, both 16 lowercase hex digits. A node of the previous release ignores both when it reads a call, so it keeps working while nodes of this release run, and what it writes has none.
- **A record without them reads `None`.** The `call` and `claim` scripts reply an empty text for an absent id and the adapter reads it as `None`; it never invents one, neither from the call id nor from a repeat's claim. A claim sent again after the attempt it took was stored without an id returns that attempt with none.
- **The in-memory Backend** has no layout to migrate and every record it holds was written by this code.

## Consequences

- A rollout needs no `ostrel migrate` for this change, and a call admitted by a node of the previous release can be claimed by a node of this one: the call has no id and nor has its attempt, because its invocation was queued without one and a claim invents none.
- A node that emits spans (a later milestone) must handle a call or attempt without an id: during a rollout or for a call that outlived one.
- A reader of the call's span id after a rollout sees `None` for a call admitted before it; the row in [DEFERRED.md](../DEFERRED.md) says so.

## Alternatives considered

- **Bump the layout version and migrate.** Rejected, as in [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md): nothing that reads the ids cannot do without them, and a version bump forces `ostrel migrate` before every rollout for a field that old nodes ignore. A migration could not invent the ids of calls in flight either.
