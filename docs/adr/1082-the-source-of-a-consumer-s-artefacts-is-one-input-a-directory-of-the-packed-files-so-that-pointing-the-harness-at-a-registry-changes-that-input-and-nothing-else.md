# 1082. The source of a consumer's artefacts is one input, a directory of the packed files, so that pointing the harness at a registry changes that input and nothing else

- Status: Accepted
- Date: 2026-12-21

## Context

The consumer harness runs on every pull request against the staged artefacts, which exist without a tag. After the first tag the same harness must run against the real registries (M10's package for the released image and the registries), and must not become a second harness.

## Decision

`consume-rust.sh` takes the artefacts as one argument, the directory of the packed `.crate` files, and `just consume-rust` packs them with `scripts/release/build-crates.sh` as the release holds them. The local registry the crates are laid out as is the one input; the node is the other (`OSTREL_BIN` or `OSTREL_IMAGE`). Nothing else in the harness names where a package comes from: the manifest names the local registry and not a path, the provenance check reads back that source, and the exchange does not know. A run against crates.io is a run whose source is a registry the lock names instead of the local one, and the read-back compares with that registry's checksums; the exchange, the contract and the verdict do not change.

The local registry is written by `scripts/release/local-registry.sh`, which `install-crates.sh` (the install of [ADR 1063](1063-the-crates-are-installed-from-a-local-registry-directory-that-replaces-the-registry-the-consumer-names-and-the-resolution-is-read-back.md)) and the consumer harness share, so that the two cannot read different registries.

## Consequences

A later language adds its own artefact directory beside this one and a command that builds and runs its consumer; it does not touch the exchange. The harness needs Docker for Redis and, with an image, for the node's binary.
