# 0231. The benchmarks measure the ostrel binary, built apart from the test-only features

- Status: Accepted
- Date: 2026-12-11

## Context

[ADR 0188](0188-the-benchmark-harness-limits-each-node-to-two-cpus-repeats-every-benchmark-and-measures-connections.md) measured `ostrel-e2e-node`, a build of the same entry point with the `test-clock` feature of `ostrel-core` on, in which every announced wait takes a process-wide mutex that the product does not have. The M2-5 record said so and could not say what it cost. The rigs need nothing from that binary: the Redis rig runs the real clock and no interference, and a dev node reads a config file.

## Decision

- **The harness launches the `ostrel` binary** by default (`--node-binary` still overrides, which is how the two builds are compared). `just bench` builds it with `cargo build --release --locked --package ostrel --features profiling` in an invocation of its own, and the Responder with `--package ostrel-e2e --bin ostrel-e2e-responder` in another: one invocation naming `ostrel-e2e` would turn `test-clock` on in `ostrel` through feature unification.
- **`storm` is a benchmark that runs only when `--only storm` names it**: the calls in flight of `unary` without the serial calls before them, so that a profile of its node is a profile of the load being diagnosed. `unary` is unchanged and still runs both.
- Nothing about the rigs' behaviour changes: the ports, the 2-CPU affinity, the Redis limits and the arguments of the M2-5 record are as they were.

## Consequences

- The numbers of `docs/benchmarks/m3.md` are of the product binary and are compared with the M2-5 record's, which are of the `test-clock` build; the record says what that difference may account for and measures it.
- A bench run starts with the profiler compiled in but not started unless `--profile` is given.
