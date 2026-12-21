# 1063. The crates are installed from a local registry directory that replaces the registry the consumer names, and the resolution is read back

- Status: Accepted
- Date: 2026-12-21

## Context

[ADR 0904](0904-the-publication-of-each-sdk-is-proven-by-dry-runs-and-a-local-registry-on-every-pull-request-and-the-real-registries-by-the-first-tag.md) promised a local registry, and its amendment deferred it: nothing installed a `.crate` into a clean consumer, so a pin a consumer cannot resolve at the version it names was first met by the post-publish job of a tag, after the crates were public. The three crates also depend on third-party crates that a local index of the three does not hold, and the three names, at the version released, now exist on crates.io, so a pin that fell through to crates.io would pass without proving anything.

## Decision

- **The index is cargo's `local-registry` source**: a directory holding the `.crate` files and an `index/` of one JSON line per crate, which `scripts/release/crates_index.py` writes from the manifest inside each `.crate` and the file's checksum. No tool is installed, and the files are the ones `build-crates.sh` wrote.
- **A consumer outside the workspace names the three with `registry = "ostrel-local"`** and `=` pins, and its `.cargo/config.toml` replaces that registry's source with the directory. The registry's URL is one that cannot be reached (`ostrel-local.invalid`), so a missing replacement fails and never resolves elsewhere.
- **Third-party dependencies come from crates.io, by dependency entry**: an entry of the index that names one of the three belongs to the local registry, and every other entry names crates.io. Source replacement is per registry, not per crate name, so this is what keeps the three names from falling through: no lookup of them is ever made in crates.io, whichever version it holds.
- **The resolution is read back**: after `cargo check`, `Cargo.lock` must list each of the three from the local registry, nothing else from it, and nothing from a path, so a patch in the settings of the machine fails the install instead of replacing a pin.
- **The test reaches no network**: stand-in crates with the three names and no third-party dependency, and cargo offline.

## Consequences

[ADR 0904](0904-the-publication-of-each-sdk-is-proven-by-dry-runs-and-a-local-registry-on-every-pull-request-and-the-real-registries-by-the-first-tag.md)'s gap is closed. Every pull request, through `package-crates`, resolves and compiles the three crates from an index; the third-party dependencies are read from crates.io, as a consumer's are. What this does not prove: that crates.io accepts the crates (its checks at publication), and the index format of crates.io itself, which the local registry's differs from in being read from files.

## Alternatives considered

- A sparse index served over HTTP: needs a server process and a port, which a test cannot keep deterministic; cargo's sparse protocol does not read files.
- `cargo-local-registry`: a tool to install and pin for what a hundred lines of Python write.
- Vendoring the third-party dependencies: it would make the install offline, at the price of a vendor directory of hundreds of crates in the job and the cost of keeping it true.
