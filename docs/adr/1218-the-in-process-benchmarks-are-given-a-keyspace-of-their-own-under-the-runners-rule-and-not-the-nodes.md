# 1218. The in-process benchmarks are given a keyspace of their own under the runner's rule, and not the nodes'

- Status: Accepted. Amends [1212](1212-the-bench-host-holds-two-backend-urls-the-reset-reads-the-admin-one-for-itself-and-the-harness-never-holds-it.md) and [1215](1215-the-remote-rig-departs-from-three-decisions-of-m11-and-says-so.md)
- Date: 2026-12-22

## Context

The remote rig hands one Backend url and one `--key-prefix` to the four benchmarks that run in process (`claim`, `branches`, `waiters`, `herd`); each seeds its keys under the prefix followed by the benchmark's name and an id. The url the bench host gives the harness is `bench-runner`'s, whose rule covers `~bench-*` and `&bench-*` and nothing else. The runbook passed the nodes' prefix (`ostrel:`) as `--key-prefix`, so every one of the four would have ended at its first seed with `NOPERM`, and four of the nine default benchmarks would have printed "not measured". The end-to-end test hid it: it gave the rig a full-access url and a prefix of its own. The records of [1212](1212-the-bench-host-holds-two-backend-urls-the-reset-reads-the-admin-one-for-itself-and-the-harness-never-holds-it.md), [1215](1215-the-remote-rig-departs-from-three-decisions-of-m11-and-says-so.md) and [1217](1217-the-unlink-accepts-a-prefix-that-ends-in-a-dash-because-the-harnesss-own-prefix-is-one.md) each described the prefix and the user differently.

## Decision

- **The harness's keyspace on the shared Backend is `bench-remote:`.** It is `locals.harness_keyspace_prefix` (the harness's own prefix `bench-` followed by `remote:`), reaches the bench host as `BENCH_HARNESS_KEY_PREFIX` in `/etc/ostrel-bench/bench.env`, and the runbook passes it as `--key-prefix`. A benchmark's keys are `bench-remote:<benchmark>-<id>:…`. `BENCH_KEY_PREFIX` stays the nodes' and is not given to the harness.
- **It lies under the runner's rule and under the reset.** `bench-runner` may write `~bench-*` and publish on `&bench-*`; `bench-admin` may unlink `~bench-*`; the reset unlinks `ostrel:` and then `bench-` ([ADR 1217](1217-the-unlink-accepts-a-prefix-that-ends-in-a-dash-because-the-harnesss-own-prefix-is-one.md)), which reclaims `bench-remote:`. The rig itself never unlinks.
- **It is never the nodes' keys.** The project refuses a node `key_prefix` that begins with `bench-`, and the nodes' keys cannot be written by `bench-runner`.
- **The remote rig keeps its rule that the prefix ends in `:`.** The delimiter keeps a benchmark's name from running into the prefix and keeps a rule over `<prefix>*` from covering another keyspace that merely begins with the same letters; it protects no reset, since the rig's prefix feeds none.
- **`tofu test` pins the seam**: the harness prefix begins with `bench-` and ends in `:`, lies under the runner's one key pattern and channel pattern and under the admin's and the reset's, and is disjoint from the nodes' prefix. The end-to-end test of the rig models the relationship: a `bench-runner` user with the rule of `valkey.tf` over the same prefix, nodes on their own prefix, and the assertion that the seeds are under the harness's keyspace while the nodes' keys stay under theirs.

## Consequences

The four in-process benchmarks can run under the runner's ACL by construction of the strings, and the local test proves they run under a Redis user with that rule. That they run on a real ElastiCache for Valkey with it is untried, and stays a row of [`DEFERRED.md`](../DEFERRED.md) for the maintainer's first run. The runner's rule is written twice (`valkey.tf` and the end-to-end test) and a change to one is a change to the other.

## Alternatives considered

- Giving the harness the nodes' prefix and the nodes' user: the harness could then publish on the nodes' channels and write their keys.
- Widening the runner's rule to the nodes' prefix: the one user the harness holds would reach the keys of the cluster it measures, which [ADR 1212](1212-the-bench-host-holds-two-backend-urls-the-reset-reads-the-admin-one-for-itself-and-the-harness-never-holds-it.md) exists to prevent.
- Making the runbook derive the prefix itself (`bench-` followed by something): a value written in the runbook is not asserted by `tofu test`; one the environment hands over is.
