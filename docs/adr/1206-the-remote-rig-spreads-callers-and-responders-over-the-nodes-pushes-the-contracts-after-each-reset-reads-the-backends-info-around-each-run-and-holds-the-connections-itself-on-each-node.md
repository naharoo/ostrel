# 1206. The remote rig spreads callers and Responders over the nodes, pushes the contracts after each reset, reads the Backend's INFO around each run, and holds the connections itself on each node

- Status: Accepted
- Date: 2026-12-22

## Context

[ADR 1202](1202-the-benchmark-bodies-run-on-a-crate-internal-rig-trait-and-the-remote-rig-refuses-at-the-command-line-what-it-cannot-honour.md) to [ADR 1204](1204-the-remote-rig-reads-the-version-and-connections-of-each-node-and-the-backends-info-and-fails-a-row-it-cannot-read-and-reports-a-disagreement.md) built the parts of the remote rig that stand alone. Decisions 35 to 40 of [M11](https://github.com/naharoo/ostrel/blob/76bd2d6a4/docs/milestones/M11.md) leave open how they are joined: how callers and Responders are spread, when the contracts are pushed, what a run waits for, where the Backend is read, which listener the connection count is read from, and which Backend url the in-process benchmarks are given.

## Decision

1. **Spreading.** Callers, Responders and the calls of `unary` and `storm` go round the nodes in turn (`Rig::client_for`, one caller for each node, and a counter for the Responders and the `callers` of `watch`). A rig of one node has one caller, so the local rig measures what it measured. `http` and the `Rig` readings that name one endpoint (`endpoint_and_token`) use the first node: the `http` benchmark's calls are not spread.
2. **Contracts.** A reset unlinks every key under the prefix, which holds the contracts, so the rig pushes the orders and billing contracts to **every** node with the control token **after** each reset and before the runs of that benchmark, never before the reset. A control token is the one given (`--control-token-env`) or the one taken from `/oauth2/token` as `--admin-id`.
3. **Quiet.** Before each run the rig reads `ostrel_calls_in_flight`, summed over the nodes, until it is zero, a counted number of reads apart ([`quiet`](../../crates/ostrel-bench/src/quiet.rs)). The gauge is exposed by the one node that holds the sampler lease and is absent where nothing is in flight, so an absent gauge reads zero.
4. **The Backend's INFO around each run.** `INFO everything` is read before and after each run of a benchmark (not each row of its table, which one run produces several of) and the difference of the Backend's CPU and commands is printed as `valkey over <benchmark> run <n>`. A Backend that cannot be read, or whose report lacks a section, fails that run: the table never carries a zero for it. The reading is over a connection of its own, as the user the Backend url names, which needs `INFO` and nothing more.
5. **Connections.** The remote `connections` holds the same number on each node (the flag counts connections for each node, as the local run counts them on its one node) and cross-checks each node's `ostrel_connections` of the listener `internal`, the name the repository's own configuration examples give the data listener, taken before and after they were held. A node whose `/metrics` has no such series fails the run, naming it. A disagreement is a line of the report and not an error ([ADR 1204](1204-the-remote-rig-reads-the-version-and-connections-of-each-node-and-the-backends-info-and-fails-a-row-it-cannot-read-and-reports-a-disagreement.md)).
6. **The HTTP Listener.** A node's HTTP Listener url is the fourth part of `--node`, or `--http-port` with `--nodes-name`; `http` without one for every node stops with the node named, and `--http-port` beside listed nodes is refused.
7. **No process.** `RemoteRig::process` answers `None`, so every reading that needs a node's process is "not read" and the run says so once (`node process: not read, the remote rig started no node`). Nothing in the module of the remote rig names a node, a cluster, a container or `/proc`; a test over its source holds that.
8. **The in-process benchmarks** (`claim`, `branches`, `waiters`, `herd`) call the Backend port and so take the Backend url given. **A Backend user that may only `INFO`, `SCAN` and `UNLINK`, as decision 11 gives `bench-admin`, cannot run their scripts**: on such a url these four rows fail with the Backend's refusal, and say so, rather than being measured on another Backend. Which credentials the bench host holds for them is the bench environment's to decide in the next stage.

## Consequences

The contracts and the quiet wait add to the time of a benchmark and none to its figures. `http` measures one node's HTTP Listener, which the record states. The remote `connections` is told as lines, not as the capacity line of the local run, because the harness reads no process of a node, so it has no node memory or limit to tell.

## Alternatives considered

- Pushing the contracts once at the start: the reset unlinks them.
- Spreading the `http` calls: the body would take a list of listeners, and the measured quantity (one node's HTTP path) would then be a blend.
- Reading `INFO` for each row of the table: one run measures several rows over one window, so a reading for each would overlap.

## Amendment

Superseded where it says otherwise by [ADR 1209](1209-a-reset-replaces-the-nodes-so-the-remote-rig-is-established-again-after-each-one.md) and [ADR 1210](1210-a-figure-of-the-remote-rig-is-attached-to-the-section-that-gave-it-divided-only-among-the-nodes-that-served-it-and-a-reading-that-cannot-be-taken-fails.md): the rig is established again after each reset; the Backend reading is per row where a row has its own section and per section where one section tells several rows ([ADR 1210](1210-a-figure-of-the-remote-rig-is-attached-to-the-section-that-gave-it-divided-only-among-the-nodes-that-served-it-and-a-reading-that-cannot-be-taken-fails.md) decision 1, [ADR 1215](1215-the-remote-rig-departs-from-three-decisions-of-m11-and-says-so.md)); only rows whose calls go through every node are divided among the nodes, and a Responder count below the number of nodes makes calls to a node without one remote dispatches; placement restarts at the first node in each run; the listener is named by `--data-listener` (default `internal`).
