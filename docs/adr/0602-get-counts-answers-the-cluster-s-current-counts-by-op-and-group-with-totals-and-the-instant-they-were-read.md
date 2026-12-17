# 0602. GET /counts answers the cluster's current counts by op and group, with totals and the instant they were read

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 22 asks for a viewer route that feeds the Overview, the rail's badges and the queued columns, with current values only.

## Decision

`GET /api/v1/counts` (viewer, no query parameter) answers `{"sampledAtUnixUs", "totals": {"callsInFlight", "queueDepth", "registrations", "freeCredits"}, "callsInFlight": [{"op","count"}], "queueDepth": [{"op","group","count"}], "registrations": [...], "freeCredits": [...]}`, lists in op and group order. An invocation no group holds yet is counted under the group `*`, as the metrics name it. It reads the Backend's `cluster_counts` and its time in one use case (`ostrel_core::live_counts`), so every node answers alike whether or not it holds the sampler lease. No history is kept and none answered: a trend is Prometheus's.

## Consequences

One more Backend read per page that shows the rail, which is two reads (the counts and the ops). A Backend that cannot answer makes the badges absent and the page that asked for them a problem page.
