# 0817. The allocator is measured on aarch64 and the x86_64 number is not taken, permanently

- Status: Accepted
- Date: 2026-12-19

## Context

The release binary ships `mimalloc` on musl. It was measured on the memory Backend in M6 (4.8 times) and on Redis on aarch64 in M7 (no difference shown), and not on x86_64: the build machine is aarch64 with no `zig` and no emulator, and a binary that was cross-built and not run is no measurement. Emulation is not a measurement either: it would measure the emulator.

## Decision

- No x86_64 number will be taken by this repository. `mimalloc` stays because M6's measurement is the reason it is there, and a run that found no gain on Redis (where the node waits on Redis, not on its allocator) is no reason to take it out.
- The commands for anyone with an x86_64 machine stay in `docs/benchmarks/m7.md`; a result they produce is a documentation change and needs no decision. The row is deleted.

## Consequences

The platform most deployments run on has no number from this repository. The allocator cannot be shown worse there than musl's own on the memory Backend, where M6 showed it far better.
