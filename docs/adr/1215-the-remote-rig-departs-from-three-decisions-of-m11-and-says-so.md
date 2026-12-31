# 1215. The remote rig departs from three decisions of M11 and says so

- Status: Accepted. Item 4 amended by [1218](1218-the-in-process-benchmarks-are-given-a-keyspace-of-their-own-under-the-runners-rule-and-not-the-nodes.md)
- Date: 2026-12-22

## Context

The review of the remote rig found that three decisions of [M11](https://github.com/naharoo/ostrel/blob/76bd2d6a4/docs/milestones/M11.md) were recorded as kept when the code does something else, and that the in-process benchmarks wrote outside the key prefix the environment limits its users to. A departure written down as compliance is the one thing a record cannot carry.

## Decision

1. **Decision 13 (a row reports the total, the total divided by three and Valkey's CPU).** The table holds the total and the percentiles. The total divided by three is told only for a row whose calls entered the nodes in turn, which is a property the row carries (`spread_over_nodes`): `unary` one in flight and 64 in flight. It is told as calls entered at each node; with fewer Responders than nodes some are served by another, and the printed note says so. `http`, `streams` and `retry` go through the first node and are not divided; the `watch` rows have no rate. Valkey's CPU is printed as `valkey over <row>` lines beside each run, outside the table.
2. **Decision 14 (`INFO` before and after each row).** It is read around the timed section. For `unary` (both rows) and `http` that is the row. `watch`, `retry`, `streams` and `connections` tell several rows from one section, and their window covers the whole section and what it started (the `connections` section starts the Responders and opens every connection); its label says `whole section`. `claim`, `branches`, `waiters` and `herd` are windowed whole, seeding included. [ADR 1204](1204-the-remote-rig-reads-the-version-and-connections-of-each-node-and-the-backends-info-and-fails-a-row-it-cannot-read-and-reports-a-disagreement.md) decision 2 and [ADR 1206](1206-the-remote-rig-spreads-callers-and-responders-over-the-nodes-pushes-the-contracts-after-each-reset-reads-the-backends-info-around-each-run-and-holds-the-connections-itself-on-each-node.md) decision 4 are read this way.
3. **Decision 39 (the benchmarks it runs).** `stream-window` is refused, with its reason ([ADR 1210](1210-a-figure-of-the-remote-rig-is-attached-to-the-section-that-gave-it-divided-only-among-the-nodes-that-served-it-and-a-reading-that-cannot-be-taken-fails.md) decision 4).
4. **The keyspace of the in-process benchmarks.** `claim`, `branches`, `waiters` and `herd` seed under `--key-prefix` followed by the benchmark and an id (the local rig keeps `bench-`). A user limited to `~PREFIX*` can write them and the reset's unlink reclaims what they leave. They need what the nodes' rule gives (scripting, the keys under the prefix), which `bench-admin` does not have: the url they are given is `bench-runner`'s, whose rule covers `bench-*`, so the prefix they are given is the harness's own keyspace `bench-remote:` and not the nodes' ([ADR 1218](1218-the-in-process-benchmarks-are-given-a-keyspace-of-their-own-under-the-runners-rule-and-not-the-nodes.md)). That is untried on a real Valkey.

## Consequences

The record can show a Valkey figure that is mostly start-up (`connections`), and says so in its label. The amendments to decisions 13, 14 and 39 are in `M11.md` with the date and the delegation, as decisions 17 and 44 are.
