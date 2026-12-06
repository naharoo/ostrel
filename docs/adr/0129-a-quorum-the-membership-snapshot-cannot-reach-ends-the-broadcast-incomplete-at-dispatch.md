# 0129. A quorum the membership snapshot cannot reach ends the Broadcast INCOMPLETE at dispatch

- Status: Accepted
- Date: 2026-12-06

## Context

A `QUORUM(n)` Broadcast with fewer than `n` groups that have a live registration was handed to the Backend, which refuses a quorum above its branches as `Invalid`; the call then never started and ended with an internal error. [§15.4](../spec/15-broadcast.md) defines the outcome of a quorum that cannot be reached (`INCOMPLETE`) and of a Broadcast whose deadline comes before its dispatch (`INCOMPLETE`, executed `NO`, no branch), and says nothing of a quorum the snapshot cannot reach at dispatch.

## Decision

The core decides it from the membership snapshot it dispatches on: where `n` is above the number of groups with a live registration, the call ends `INCOMPLETE`, executed `NO`, with no branch dispatched, through the failure of an unclaimed attempt with no retry (`INCOMPLETE` is not an outcome a policy retries), the shape [§15.4](../spec/15-broadcast.md) gives a Broadcast whose deadline passes before dispatch. Nothing runs for a result that cannot count. A key's Dedup Record follows that case, which completes it as every `INCOMPLETE` does; the Redis Backend released it, and now completes it as the in-memory Backend does ([F223](../spec/f-conformance-catalogue.md), [F224](../spec/f-conformance-catalogue.md)).

With no group that has a live registration the rule for a call that finds none outranks it: the call waits for a responder or ends `NO_RESPONDERS`, since a group that registers during the wait may make the quorum reachable. The same holds for a call that waits: when the `Wait` reaper or the wake finds live groups, but fewer than the quorum, the call ends `INCOMPLETE` at once, not at the end of its wait, and both Backends accept this one failure for a call still inside its wait (any other failure of a waiting call is stale until the wait has ended). The Backends keep refusing a quorum above the groups of a dispatch as `Invalid`, so a node that did not check cannot start a Broadcast no result of which could count.

## Consequences

- A caller learns at once that its quorum cannot be reached, with `attempts` 0, instead of an `INTERNAL`.
- A group that registers a moment after the snapshot does not rescue the call; the caller retries.

## Alternatives considered

- **Dispatching to the groups there are and ending `INCOMPLETE` when they finish.** It runs handlers for a result the caller cannot get, which a Broadcast that has side effects must not do.
- **Waiting for more groups to register.** The spec's wait is for a responder, not for a number of groups; it would hold the call to the deadline for a condition nobody promised.
