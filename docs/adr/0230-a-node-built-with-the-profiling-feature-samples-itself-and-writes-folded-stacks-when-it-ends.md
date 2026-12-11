# 0230. A node built with the profiling feature samples itself and writes folded stacks when it ends

- Status: Accepted
- Date: 2026-12-11

## Context

The M2-5 record could not say which code of the node a call waits in: the build container has no `perf` and no capability to use one. M3 redesigns the Session conversation and needs a profile of the node it measures, taken on the machine the benchmarks run on.

## Decision

- **The profiler is `pprof` 0.15.0 inside the `ostrel` process**, one entry in `[workspace.dependencies]` with default features off, optional in the `ostrel` crate behind the off-by-default feature `profiling`. Neither the `flamegraph` feature (it pulls `inferno`) nor `prost-codec` is enabled: the profile is a text file of folded stacks (`thread;root;...;leaf samples`, one line per distinct stack, lines sorted, `;` and line breaks inside a name replaced), which any flame graph tool renders outside the build. The dependency's licence (Apache-2.0) and those of the crates it adds pass `cargo deny check licenses bans sources` with `deny.toml` unchanged.
- **The request is the environment variable `OSTREL_PROFILE_OUTPUT`**, the path of the file. A binary built with the feature and given the variable samples every thread of the process (CPU time, 997 samples a second, the libraries `libgcc`, `pthread` and `vdso` blocked, `libc` not: see below) from before the runtime starts, and writes the file when the command ends, after the drain. A binary built without the feature **refuses** the variable, exits 1 and says so on standard error, so that a profile that was asked for is never silently not taken; the empty variable is refused in both builds; a file that cannot be written fails the process with exit 1 naming the path. With the variable unset the binary does nothing different.
- **The bench takes `--profile <dir>`.** It gives the node of each run of each benchmark a file of its own, `<dir>/<backend>-<benchmark>-run<N>.folded`, ends the node with `SIGTERM` after the measurement and waits for it to exit successfully (the file is written by then), and fails the run if it does not. `just bench` builds `ostrel` with `profiling`. The sampling is on only where `--profile` is given: a run without it measures a node whose profiler never started.
- **The profile is a CPU profile.** It shows where the node's threads spend CPU, not where a call waits off the CPU; a wait is found by what the profile does not show (a thread idle while calls queue) and by the node's own per-method timings, and both are said where they are used.

## The blocklist and the risk accepted

`pprof` takes a sample inside a `SIGPROF` handler, and unwinds the stack there with the unwinder of `libgcc` through `backtrace`. Its documentation says that unwinder is not safe to use from a signal handler: a tick that lands while the thread is inside it, for example while it propagates an exception, can deadlock. Its `blocklist` drops any sample whose interrupted instruction is inside a named library, and its documentation recommends `libc`, `libgcc`, `pthread` and `vdso`: `libgcc` and the two others to avoid the deadlock in the unwinder, `vdso` because its unwind data is wrong on some distributions. The documentation does not say why `libc` is in the list beyond grouping it with the deadlock.

- **Blocked: `libgcc`** (the deadlock above), **`vdso`** (wrong unwind data), **`pthread`** (the library's own safety list; on the glibc of the build container `libpthread.so.0` is an empty stub, so it matches nothing and costs no sample).
- **Not blocked: `libc`**, so that samples inside system calls, `malloc`, `free` and `memcpy` are kept. What the argument for it covers: in the build container (Debian 13, glibc 2.41, gcc 14) `libgcc_s.so.1` imports `_dl_find_object` and does not import `dl_iterate_phdr` (`readelf --dyn-syms`: 1 line for the first, 0 for the second), so the unwinder finds unwind data without the loader's lock, which removes the deadlock of a tick that lands in libc while the interrupted thread holds that lock. What it does not cover: the other ways a tick inside libc can go wrong, which are the handler's own calls into libc taking a lock the interrupted thread holds (the allocator's, `stdio`'s) or not being async-signal-safe; pprof's handler was not audited for them. The evidence for them is empirical only: every profiled run made while this was written, of 20 000 calls, took about a fifth of its ticks inside libc (a thousand and more each) without a hang or a crash, and the 781 s release run of the record, profiled with no blocklist at all, took 313 k samples (a fifth of that, if the fraction held, is tens of thousands inside libc; not measured for that run) and finished. That is the **risk accepted**: it would show as a bench run that stalls after its bound, or a node that dies, with nothing in the output naming the profiler; a stalled or dead profiled node is therefore to be read as that first.
- **What blocking `libc` costs**, measured: with `libc` blocked a 20 000-call `storm` run on the memory Backend holds 4 281 to 4 403 samples, with it not blocked 5 451 to 5 704 (three runs each; the raw folded files are in the work package's `.brief/profiles/trial-blocklist-committed` and `-libc`, not committed, as the record `docs/benchmarks/m3.md` says of its raw files): about a fifth of the samples are inside libc. Blocking `libc` is therefore not what left the first trial with a handful of samples; that trial ran at 99 samples a second, and no raw file of it was kept.

## Consequences

- The profiler's cost is measured and recorded in `docs/benchmarks/m3.md`.
- A profile of a node includes its start and its drain, and the samples of every thread, the harness's included only for the node's own process.
- The signal-based sampler runs inside the node: it can perturb what it measures, which is why a number is never compared across a profiled and an unprofiled run.

## Alternatives considered

- `perf`: not available in the build container and not installable there.
- `pprof` with `flamegraph` or the protobuf output: needs `inferno` or `prost` codecs for no gain over a text format a tool renders later.
- The library's own blocklist, `libc` included: safest, and drops about a fifth of the node's samples (measured above), among them its system calls and allocation.
- No blocklist at all (the first version of this change): also drops nothing, and leaves the unwinder's deadlock open for `libgcc` and the vdso too.
