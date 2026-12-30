# 1574. The requests of a node are counted under `shard="all"` and under each shard they reached

- Status: Accepted
- Date: 2026-12-30

## Context

`ostrel_backend_requests_seconds` and `ostrel_backend_errors_total` carried `shard="all"` for every request a node made, and only the readiness probe was counted under a shard index. An operator saw which shard was down but not which one made calls slow.

## Decision

On a Backend of several shards, each shard is wrapped (`ShardMetered`) and times every method the router calls on it, by method and by the kind of its failure, under the shard's index. The node-level series stay: a request as the node makes it is still counted under `shard="all"`.

One node-level request is therefore counted twice: once under `all`, and once under every shard it touched. A request that reaches three shards adds one to `all` and one to each of the three. The series are two views of the same traffic, and **a sum over the `shard` label counts a request more than once**: a dashboard that wants the node's requests reads `shard="all"`, and one that compares shards reads the indices and never adds `all` to them. The readiness probe no longer counts a request of its own, as the wrapper counts it. A Backend of one shard has no wrapper and only the `all` series.

## Consequences

A slow or failing shard is found by its series. `sum by (shard)` over everything and `sum(rate(...))` without a filter on `shard` over-count by the number of shards a request reaches; the spec's metric table says so, and the operations skill and guide tell it to dashboards. The cost is one more observation per shard a request reaches.
