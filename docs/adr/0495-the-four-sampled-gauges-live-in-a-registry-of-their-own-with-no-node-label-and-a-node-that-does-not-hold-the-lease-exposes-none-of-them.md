# 0495. The four sampled gauges live in a registry of their own with no node label, and a node that does not hold the lease exposes none of them

- Status: Accepted. Amended by [0502](0502-the-cost-of-the-redis-read-is-one-hash-read-per-registration-and-op-it-writes-and-the-node-label-is-the-codes-choice.md)
- Date: 2026-12-15

## Context

[§28.3](../spec/28-observability.md) lists the four gauges with the labels `op` and `group` and says every metric carries the `node` label as a constant of the registry. A sum over nodes of a gauge that is a fact of the cluster must be the truth.

## Decision

The four are registered in a second registry of the node's metrics that carries no constant label, rendered after the first in one exposition; every other metric keeps its `node` label. A reading replaces what was shown: a label set that is not in the new reading is removed, so an op or group that disappears from the counts disappears from the exposition. A node that does not hold the lease, or whose read failed, shows an empty reading, and a family with no series is not in the exposition at all: absent, not zero.

`observability.metrics.group_label` applies as it does to the other metrics: where it is false, the three gauges that carry `group` leave it out and sum the groups of an op. The unassigned queue is the group `*` of `ostrel_queue_depth`. A count above the largest gauge value is shown as that value.

## Consequences

An alert on `ostrel_registrations` needs no `node` aggregation. A scrape of a standby node shows none of the four series, which a dashboard reads as absent.
