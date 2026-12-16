# 0542. cargo-zigbuild is pinned to 0.25.0 and zig is installed from its hash-checked wheel by one script, outside the repository for local runs

- Status: Accepted. Amends [0532](0532-the-release-binaries-are-static-musl-builds-made-by-cargo-zigbuild-named-by-target.md)
- Date: 2026-12-16

## Context

CI installed the latest `cargo-zigbuild` and `ziglang==0.15.2` without hashes, while the local proof used one cargo-zigbuild version (0.25.0) and a zig tarball; ADR 0532 named a directory of the work package, which does not outlive it.

## Decision

Every workflow names `cargo-zigbuild@0.25.0`. `scripts/install-zig.sh <directory>` creates a virtual environment, installs `ziglang` from `scripts/zig-requirements.txt` with `--require-hashes` (the hashes of the 0.15.2 wheels for Linux and macOS, x86_64 and aarch64) and prints its `bin` directory for the `PATH`; the `release-build`, `kind-acceptance` and `release` workflows call it. Locally the same versions are installed outside the repository for the run.

## Consequences

A different wheel under the same version fails the install. A new zig or cargo-zigbuild is a change of the requirement file and the pin, in one commit. A platform without a listed wheel (Windows, 32-bit) cannot install it.
