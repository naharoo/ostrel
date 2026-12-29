# 1524. The node probes the shards together, each bounded by its own command timeout

- Status: Accepted. Amends [1522](1522-a-node-is-ready-while-its-home-shard-answers-and-shows-each-shards-health.md)
- Date: 2026-12-29

## Context

The probe of a sharded Backend asked each shard for its time in turn, so the last probe of a cluster with several unresponsive shards began up to one `command_timeout` for every shard before it.

## Decision

The node asks every shard for its time at once and waits for every answer. Each probe is bounded by the `command_timeout` of its own shard as before, so the whole probe takes about one `command_timeout`, whatever the number of shards. Each shard's answer is recorded as it comes (request timing, `ostrel_backend_shard_up`, the listing), and the Backend counts as answering when the home shard did, as before.

## Consequences

A probe's length no longer grows with the unresponsive shards, so the freshness window holds for any shard count. The answers and their metrics are those of the sequential probe.
