# 0701. `members` takes the asking node and each group carries the asker's slice of it

- Status: Accepted
- Date: 2026-12-18

## Context

Group selection for a locally served call (M8) needs to know, per group, whether the node that admits the call holds a live registration with credits of its own. The Backend already stores `Registration.node_id` and `members` did not say it.

## Decision

`Backend::members(op, asker)` takes the node that asks. Each `GroupInfo` gains `local_registrations` and `local_credits`: the part of `live_registrations` and `advertised_credits` that belong to `asker`'s live registrations. It is a two-way split of the totals, never a breakdown by node, because the asker only ever needs to know whether capacity exists on itself. A node that holds none, or that no one has heard of, is answered the totals and a zero slice, never an error. The slice follows the same lease and credit rules as the totals (a renewal replaces credits, a re-bound registration moves between slices, a removed or lapsed one leaves).

Every caller names its own node: the dispatcher, the reselection of the queue reaper, the waiters and the ops listing of the Admin API. The registry's breaking-change check only asks whether any live registration serves an op, which is `registrations` filtered by the op, so it asks no node and the offline `contract check` still has none to name.

Conformance rows F429 to F431 pin the slice on every adapter; the Redis `members` script reads the registration's `node` field it already stores, in the same atomic step.

## Consequences

One more argument on a method every dispatch calls, one more field per group, no new state and no new round trip. A reader that has no use for the slice still names a node; the ones that do not have a node use a listing that needs none.

## Alternatives considered

- A separate `members_on(op, node)` beside `members`: two methods to keep in step, and a caller that wants totals and slice reads twice.
- A per-node breakdown of every group: a payload that grows with the cluster for a question that has a two-way answer.
- `asker: Option<&NodeId>`: a flag in the type that lets a caller skip naming itself, and the callers all have a node.
