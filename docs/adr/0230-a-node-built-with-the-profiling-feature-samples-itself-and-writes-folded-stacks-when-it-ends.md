# 0230. A node built with the profiling feature samples itself and writes folded stacks when it ends

- Status: Accepted
- Date: 2026-12-11

## Context

The M2-5 record could not say which code of the node a call waits in: the build container has no `perf` and no capability to use one. M3 redesigns the Session conversation and needs a profile of the node it measures, taken on the machine the benchmarks run on.

## Decision

- **The profiler is `pprof` 0.15.0 inside the `ostrel` process**, one entry in `[workspace.dependencies]` with default features off, optional in the `ostrel` crate behind the off-by-default feature `profiling`. Neither the `flamegraph` feature (it pulls `inferno`) nor `prost-codec` is enabled: the profile is a text file of folded stacks (`thread;root;...;leaf samples`, one line per distinct stack, lines sorted, `;` and line breaks inside a name replaced), which any flame graph tool renders outside the build. The dependency's licence (Apache-2.0) and those of the crates it adds pass `cargo deny check licenses bans sources` with `deny.toml` unchanged.
- **The request is the environment variable `OSTREL_PROFILE_OUTPUT`**, the path of the file. A binary built with the feature and given the variable samples every thread of the process (CPU time, 997 samples a second, no library blocked: pprof's example blocklist of libc drops every sample that lands in a system call and left a profile of 21 samples in 1.7 s of load) from before the runtime starts, and writes the file when the command ends, after the drain. A binary built without the feature **refuses** the variable, exits 1 and says so on standard error, so that a profile that was asked for is never silently not taken; the empty variable is refused in both builds; a file that cannot be written fails the process with exit 1 naming the path. With the variable unset the binary does nothing different.
- **The bench takes `--profile <dir>`.** It gives the node of each run of each benchmark a file of its own, `<dir>/<backend>-<benchmark>-run<N>.folded`, ends the node with `SIGTERM` after the measurement and waits for it to exit successfully (the file is written by then), and fails the run if it does not. `just bench` builds `ostrel` with `profiling`. The sampling is on only where `--profile` is given: a run without it measures a node whose profiler never started.
- **The profile is a CPU profile.** It shows where the node's threads spend CPU, not where a call waits off the CPU; a wait is found by what the profile does not show (a thread idle while calls queue) and by the node's own per-method timings, and both are said where they are used.

## Consequences

- The profiler's cost is measured and recorded in `docs/benchmarks/m3.md`.
- A profile of a node includes its start and its drain, and the samples of every thread, the harness's included only for the node's own process.
- The signal-based sampler runs inside the node: it can perturb what it measures, which is why a number is never compared across a profiled and an unprofiled run.

## Alternatives considered

- `perf`: not available in the build container and not installable there.
- `pprof` with `flamegraph` or the protobuf output: needs `inferno` or `prost` codecs for no gain over a text format a tool renders later.
- A blocklist of libc, as the library's own example has: it hides system calls.
