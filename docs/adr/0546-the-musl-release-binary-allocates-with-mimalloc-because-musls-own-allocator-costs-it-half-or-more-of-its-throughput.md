# 0546. The musl release binary allocates with mimalloc, because musl's own allocator costs it half or more of its throughput

- Status: Accepted. Amends [0532](0532-the-release-binaries-are-static-musl-builds-made-by-cargo-zigbuild-named-by-target.md). Amended by [0556](0556-the-idle-node-measures-28-mib-with-mimalloc-not-the-7-4-mib-it-measured-before-it.md)
- Date: 2026-12-16

## Context

ADR 0532 left the cost of musl's allocator to a measurement. The shipped binary was benchmarked against the glibc build of the same commit: musl's allocator gave 79 % less throughput and a p99 3.8 times higher in one round, and 53 % less with a p99 86 % higher in another ([benchmarks](../benchmarks/m6.md)), against a threshold of 10 %.

## Decision

`ostrel`'s `main.rs` makes `mimalloc::MiMalloc` its global allocator under `cfg(target_env = "musl")` only; the glibc builds of tests and benchmarks are unchanged. `mimalloc` 0.1 is a workspace dependency without default features, MIT licensed, built by `cc`, which `cargo-zigbuild` points at zig; it links statically, and `just dist` and `just release-check` pass. With it the aarch64 musl binary is 16 % above glibc in throughput and 11 % below in p99. The binaries are 27 MB (aarch64) and 31 MB (x86_64).

## Consequences

One C library is built into the release binary; the dependency is listed for the maintainer. No test pins the allocator: the benchmark is the evidence, and a build that dropped the attribute would show in it. The x86_64 binary was built and linked statically but not benchmarked.
