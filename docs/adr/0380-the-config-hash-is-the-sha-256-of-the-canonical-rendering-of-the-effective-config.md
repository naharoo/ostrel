# 0380. The config hash is the SHA-256 of the canonical rendering of the effective config

- Status: Accepted. Supersedes [0359](0359-node-started-records-the-version-and-a-hash-of-the-effective-config.md). Amended by [0645](0645-the-config-hash-covers-the-loaded-clients-as-digests-and-means-the-same-config-at-the-same-version.md)
- Date: 2026-12-14
- Relation: Supersedes [0359](0359-node-started-records-the-version-and-a-hash-of-the-effective-config.md)

## Context

[ADR 0359](0359-node-started-records-the-version-and-a-hash-of-the-effective-config.md) hashed the `Debug` rendering of the parsed config. That rendering is not a format: it changes with the compiler and with the rename of a Rust field, so two nodes of one config on two builds disagree during every rolling upgrade, and the hash cannot be served or recomputed by anything but the same binary. [§29.1](../spec/29-control-plane.md) also lists `GET /config` with "config hash".

## Decision

The hash of the config is `sha256:` and the 64 lowercase hex digits of the SHA-256 of the canonical rendering. The canonical rendering is the JSON of the effective config (every default applied) with the config's own key names ([ADR 0381](0381-the-config-tree-serialises-with-the-key-names-it-is-read-with-and-a-secret-as-its-reference.md)), object keys sorted by their bytes at every depth, array order kept, and no whitespace between tokens. `ostrel_config::CanonicalConfig` renders it once and gives both the bytes and the hash, so `node.started` and `GET /config` cannot hash different things. Durations, sizes and the other scalars are written in the one spelling the config reads, so `"30s"` and `"30000ms"`, or `"16MiB"` and `16777216`, are one value and one hash. Two configs that differ in the order of their keys or in spelling out a default hash alike; two that differ in a value hash apart.

## Consequences

The hash is the same on every build of every version that reads the config alike, and a change of the config schema that changes the rendering (a new key with its default) changes the hash of every config, which is the intended signal that the binary reads the config differently. The node renders the config once at start; a config that cannot be rendered (a path that is not UTF-8, which the loader never produces) stops the start.

## Alternatives considered

Hashing the file's bytes: rejected as in 0359. Keeping the `Debug` rendering and adding a golden test: rejected, the compiler is free to change it.
