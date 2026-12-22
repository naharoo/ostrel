# 1210. A figure of the remote rig is attached to the section that gave it, divided only among the nodes that served it, and a reading that cannot be taken fails

- Status: Accepted
- Date: 2026-12-22

## Context

The review of the first remote rig found figures that were quietly wrong: the Backend's `INFO` delta spanned Responder start-up, warm-up and both `unary` rows, was never attached to a row, and was told once for a run (ADR 1204 said each row, ADR 1206 each run); every rate was divided by the number of nodes though `http` and the streams go through one; the one Responder of the default sat on a different node in each run; an absent or unparsable gauge read as zero; `stream-window` printed a row with no figure; a key prefix without a delimiter would unlink the keys of other prefixes; and a connection count compared a count of streams opened with a gauge read once.

## Decision

1. **A window for a section.** The Backend's `INFO` is read before and after the timed section of a row and the difference is printed as `valkey over <row>`: for `unary call, 1 in flight`, `unary call, 64 in flight` (in `unary` and in `storm`) and `http call, 64 in flight` one window for each row. `watch`, `retry`, `streams` and `connections` produce several rows from one section; their window is that section, and its label says `whole section` and what it started (for `connections`, every Responder and connection). The in-process benchmarks (`claim`, `branches`, `waiters`, `herd`) are windowed whole, seeding included, and say so in the label. A window that cannot be read fails its benchmark. The deltas are printed beside each run and are not aggregated over runs.
2. **Per node only where it is true.** A rate is told in all and for each node only for a row that carries `spread_over_nodes`, which the benchmark sets where its calls entered the nodes in turn: `unary call, 1 in flight` and `unary call, 64 in flight`. It is calls entered at each node, not calls served. `http` (the first node's HTTP Listener), the streams and the retries go through one caller and are not divided; the `watch` parties attach round robin and carry no rate. (Amended 2026-12-22: the first text said the serial calls went through one caller, which they do not.) With `--responders` fewer than the nodes, calls to a node without a Responder are remote dispatches, and the record states `--responders`.
3. **Quiet.** The calls in flight are read after the Responders registered. An absent `ostrel_calls_in_flight` is zero only when another of the four sampled gauges is exposed by some node (the sampler is reporting); with none exposed the wait goes on and fails with that, and a value that is not a non-negative whole number fails naming the series. No reading is turned into zero.
4. **`stream-window` is refused** on the remote rig, with the reason: it reads the entries of a call's stream in the Backend and the memory of a node, the rig reads neither, and a row of "not counted" is worse than no row. This departs from decision 39, which lists it as allowed, because the figure the decision wants cannot be taken. A `watch` that stops fails the run on it.
5. **Prefix.** A key prefix must end in `:`, at the command line and again in the unlink.
6. **Connections.** The cross-check compares the connections opened with the increase of the sum of `ostrel_connections` of the named listener (`--data-listener`, default `internal`), read until it reaches what was opened or a counted number of reads has passed; the word is `opened` everywhere, and what the calls do after the release is told apart as held to the end.
7. **Refusals first.** Every refusal of a flag or benchmark is made before any environment variable is read, wherever the flag stands.

## Consequences

The Backend's CPU of a `watch` row is the whole watch section's. The remote record cannot report `stream-window`.
