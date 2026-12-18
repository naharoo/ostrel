# 0644. A node publishes that it drains with the counts of its heartbeat

- Status: Accepted
- Date: 2026-12-17

## Context

`GET /nodes` listed a node as `alive` for as long as its lease held, and a node that is draining (not ready,
moving its callers away, waiting for its connections) renews its lease until the drain ends. An operator reading
the list could not tell a node that was leaving from one that was serving.

## Decision

- `NodeCounts` (what a node publishes with each renewal of its lease) gains `draining`, stored by both adapters
  with the counts (a hash field of the node's record on Redis, additive, empty with the counts) and answered by
  `nodes()`. The conformance test of the counts (f405) is written first and runs on every target.
- The node publishes `true` from the moment it withdrew `NotDraining`, which is the first step of its drain and
  therefore also through `node.ready_grace`; a given-up housekeeping kind withdraws another check and is not a
  drain.
- `GET /nodes` shows `draining` beside the counts, absent where they are, never `false` for a record that
  published nothing.
- The flag follows the heartbeat: at most one `HEARTBEAT_INTERVAL` (5 s) after the drain began. A node that
  drains in less than that never shows it.

## Consequences

- The UI and `ostrel ctl` can mark a leaving node; a rolling restart is visible in the list.
