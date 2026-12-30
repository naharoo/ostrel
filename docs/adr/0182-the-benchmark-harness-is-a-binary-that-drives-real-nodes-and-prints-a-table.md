# 0182. The benchmark harness is a binary that drives real nodes and prints a table

- Status: Accepted; amended by [0188](0188-the-benchmark-harness-limits-each-node-to-two-cpus-repeats-every-benchmark-and-measures-connections.md)
- Date: 2026-12-08

## Context

[ADR 0028](0028-performance-targets.md) names non-binding performance targets and a benchmark harness from M2 onward, run also against a Redis the size of a small managed instance. The M2 rows that left a cost unmeasured name the same harness. `just bench` ran `cargo bench` over crates that have no benchmark.

## Decision

- `crates/ostrel-bench` is a library and a binary. The library holds what has logic of its own and is unit-tested: the percentile of a set of samples, the table, the command line. The binary starts real nodes and Responders through the `ostrel-e2e` harness, drives them over the SDK, and prints one table with a row (name, n, p50, p99, max, rate) for each measurement. It uses no benchmark framework: a plain sorted vector and the standard clock are enough for the numbers asked of it.
- `just bench [flags]` builds the node and Responder binaries in release mode and runs the harness. It is not part of `just ready`, `just test` or CI, and asserts no number: a missed target is recorded, not failed.
- A run on Redis starts the container with a limit of 2 CPUs and 3 GiB of memory without swap, and prints what the container's cgroup says it may use. A run on the memory Backend starts `ostrel dev`.
- The numbers of a run live in [`docs/benchmarks/m2.md`](../benchmarks/m2.md), each beside its target or the bound its row names, with the machine they ran on. They are indicative: the harness runs the nodes, the Responder, the caller and Redis on one machine.
- Measurements that need a cost the node does not show from outside (the duration of a waiter pass, of a claim, of the read of a Broadcast's branches) are not built: showing them needs a metric or a hook in a production crate, which is a decision of its own. Each such row of [`docs/milestones/M2.md`](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md) keeps what is left.

## Consequences

- A regression is found by running `just bench` and reading the page, not by CI.
- `ostrel-e2e` starts a Redis with limits (`Redis::start_limited`, `Cluster::start_limited`); a cluster that asks for none starts as before.
- The unit tests of the harness run in `just test`; its measurements are never tests.

## Alternatives considered

- `criterion` or `divan` in `benches/`: a dependency and a harness for numbers that are one sorted vector, and neither starts nodes or containers.
- Benchmarks as `ostrel-e2e` tests: they would run in `just e2e` and CI, and a number would look like an assertion.
