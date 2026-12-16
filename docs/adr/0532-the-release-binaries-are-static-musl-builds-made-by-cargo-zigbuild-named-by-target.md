# 0532. The release binaries are static musl builds made by cargo-zigbuild, named by target

- Status: Accepted. Amended by [0542](0542-cargo-zigbuild-is-pinned-to-0-25-0-and-zig-is-installed-from-its-hash-checked-wheel-by-one-script-outside-the-repository-for-local-runs.md), [0546](0546-the-musl-release-binary-allocates-with-mimalloc-because-musls-own-allocator-costs-it-half-or-more-of-its-throughput.md)
- Date: 2026-12-15

## Context

The spec asks for one statically linkable `ostrel` for Linux x86_64 and aarch64 on musl. Nothing built it. The build container is aarch64 Linux with a gnu toolchain; CI is one `ubuntu-latest` (x86_64) runner. No crate in the dependency graph needs a C library at run time: `ring` compiles its own C and `rustls` carries the TLS, so there is no OpenSSL.

## Decision

`cargo zigbuild --release --locked --package ostrel --target <triple>` builds `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`, using `zig` as the C compiler and linker, from one machine of either architecture. `rust-toolchain.toml` lists both targets. `just dist` builds both into the git-ignored `dist/` as `ostrel-<triple>` with `SHA256SUMS`, fails unless `file` calls each statically linked, and runs the binary of the machine's own architecture (`--version`, and `version` with both features off). `[profile.release]` is unchanged.

The tooling (`zig` 0.15.2 and `cargo-zigbuild`) is installed by CI and by whoever runs the recipe; neither is a crate dependency. Locally the pinned zig tarball and `cargo binstall cargo-zigbuild` are installed into the worktree's untracked `.brief/tools`, which the build container sees as `/work/.brief/tools`.

## Consequences

Both architectures build from either machine; the one that is not the machine's own is executed under emulation where Docker offers it and otherwise by CI. musl's allocator is slower than glibc's under contention; that is a measurement for the benchmarks, not a reason against static linking. A release binary is 27 MB (aarch64) and 30 MB (x86_64) with the unchanged profile.
