# 0028. Performance targets

- Status: Accepted
- Date: 2026-12-03

## Context

Without stated targets, performance work has no direction and sizing guidance has no basis. Many users will run Ostrel against small managed Redis instances, so behaviour on constrained Backends matters as much as peak numbers.

## Decision

Non-binding targets, with no CI gate:

- ≤ 5 ms p99 added latency per unary call in-cluster with Redis;
- ≥ 5,000 unary calls/s per 2-vCPU node;
- ≥ 20,000 concurrent connections per node.

A benchmark harness measures these from M2 onward. Benchmarks also run against a resource-constrained Redis comparable to AWS ElastiCache `cache.t4g.medium` (2 vCPU, ~3 GiB memory, burstable), for example a container with matching CPU and memory limits, to validate behaviour and sizing guidance on small instances.

## Consequences

- Design choices (Backend round trips per call, Lua script cost, connection handling) can be judged against concrete numbers.
- Missing a target does not block a merge; regressions are found by running the benchmarks, not by CI.
- The benchmark harness is extra infrastructure to maintain from M2.
