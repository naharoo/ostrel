# 1207. The remote rig is proven against a local cluster by tests of `ostrel-e2e` that build the harness, and its seam is proven by what the module can name

- Status: Accepted
- Date: 2026-12-22

## Context

M11a asks for a test in which the remote rig, given only a local three-node cluster's endpoints, credentials and Backend url, produces a row for every benchmark it allows, and for a test that it started no node and read no process. The nodes are the `ostrel-e2e-node` binary. `just test` excludes `ostrel-e2e`, so that binary is built only where `just e2e` builds it, and a binary of one package has no `CARGO_BIN_EXE_` in the tests of another.

## Decision

1. **Where it runs.** The tests are `remote_rig` in the end-to-end suite of `ostrel-e2e`, so they run where the node binary is built (`just e2e`, and the CI job that runs it) and never as part of `just test`. A test that skipped itself where the binary was missing would read as passed; these are absent from `just test` and fail, with cargo's output, wherever they run and cannot build the harness.
2. **How it gets the harness.** Each builds `ostrel-bench` with the cargo that runs it (`CARGO`), `--locked`, into the target directory and profile of the node binary it was given, and runs the binary it built as the bench host would: through the command line and the environment, with the secrets in variables of the child and none set in the test's own process. A build bound and a run bound are failure bounds only. The child is killed when the test ends, also when it fails.
3. **Three tests, three clusters.** The benchmarks the nodes serve (`unary`, `storm`, `http`, `watch`, `retry`, `connections`, `streams`, `stream-window`, two runs each, so that the reset cadence is seen), the two cheap ones that call the Backend port in process (`claim`, `branches`), and the two that take minutes (`waiters`, `herd`) are measured by one test each, on a cluster of its own, configured as the bench environment configures a node (an HTTP Listener, the retry policy the `retry` benchmark measures). They ran in 73 s, 54 s and 450 s on a debug build with two test threads. The last is slow because those benchmarks have fixed sizes; a size the test could pass would shorten it and is not built.
4. **What they assert.** The version line of each node; a progress line and no failure for every run of every allowed benchmark; the rows that name the allowed bodies; one reset for each benchmark and none for each run, counted by the reset command's own output file; the Backend's reading line for every run; the cross-check of the connections it held; and that it printed no reading of a node's process.
5. **The seam.** "Starts no node, reads no process" is held by construction: the readings of a node's process live on `NodeProcess`, whose only constructor is private to the module of the local rig, and the module of the remote rig has no name for a node, a cluster, a container or a command. A unit test reads the source of that module and fails if any of them appears. It proves the module cannot be edited to do so unnoticed, not that no other module will; the compiler holds the constructor.

## Consequences

The first run in a fresh target directory pays for one more build. The tests need Docker, as the rest of the suite does. What it does not prove is behaviour on ElastiCache, a TLS Backend url, or a Backend user without scripting rights (decision 8 of [ADR 1206](1206-the-remote-rig-spreads-callers-and-responders-over-the-nodes-pushes-the-contracts-after-each-reset-reads-the-backends-info-around-each-run-and-holds-the-connections-itself-on-each-node.md)).

## Alternatives considered

- A test in `ostrel-bench`: it would run in `just test` without the node binary, and either fail there or have to skip.
- A `build.rs` or an artifact dependency to build the nodes for `ostrel-bench`: unstable, or a new dependency edge the architecture rules do not allow.
- A build step added to `just test`: changes the gate for one test, which the brief does not allow.

## Amendment

The tests build the harness in the node binary's profile and use the path cargo reports; the harness runs in its own process group that is killed when the test ends however it ends, and the test waits for the group to be empty. The seam test claims only what it checks: no remote module names a node, a Redis, a container or `/proc`, and only the reset module starts a command. The reset of these tests restarts no node: replacement of nodes after a reset is proven against a double that moves the endpoints ([ADR 1209](1209-a-reset-replaces-the-nodes-so-the-remote-rig-is-established-again-after-each-one.md)), not end to end.

The seam tests scan every module the remote run reaches, and the harness's process group is checked and killed by the `kill` program and not through a shell ([ADR 1216](1216-the-remote-rigs-reestablishing-is-tested-through-the-access-it-is-given-and-the-processes-of-a-test-or-a-reset-are-ended-as-a-group-by-the-kill-program.md)).
