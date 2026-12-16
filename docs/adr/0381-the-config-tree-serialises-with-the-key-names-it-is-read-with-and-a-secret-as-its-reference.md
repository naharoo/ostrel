# 0381. The config tree serialises with the key names it is read with, and a secret as its reference

- Status: Accepted. Amended by [0393](0393-an-inline-client-secret-hash-is-rendered-as-a-digest-of-it-never-as-itself.md)
- Date: 2026-12-14

## Context

The canonical rendering of the effective config ([ADR 0380](0380-the-config-hash-is-the-sha-256-of-the-canonical-rendering-of-the-effective-config.md)) needs `Serialize` for the whole config tree, about a hundred types of which seventeen read their keys by hand, among them every section that holds a secret. A secret is written in the file as `foo_env` or `foo_file` (and a client secret hash also as `hash`), never as a value.

## Decision

Every config type implements `Serialize` with the keys `Deserialize` reads: derived where `Deserialize` is derived, with the same `rename`, `default` and `deserialize_with` (a `serialize_with` of the same name); written by hand where `Deserialize` is, each by destructuring its struct with no `..`, so a field added to it does not compile until it is written. The round trip over Appendix B, the fixtures, the e2e node template and the dev node's config (parse, serialise, parse, equal) pins the key names.

A secret is written as the key that references it: `foo_env: NAME` or `foo_file: path`, through two helpers of `secret.rs`. `SecretValue` does not implement `Serialize` and no config type holds one, so a resolved value cannot reach the rendering without a type that holds one being made serialisable, which the compiler refuses. A client secret `hash` is not a secret and is written as it was set. Optional keys that are unset are written as `null`, which the config reads as unset; unset secret keys are omitted.

## Consequences

The `Serialize` of a section changes only when its `Deserialize` does, and the round-trip test fails when they drift for a key an example config sets. A new secret-bearing section must use the two helpers; a planted-secret test enumerates `secret_references` so a new one is not forgotten silently.

## Alternatives considered

A redacting `Serialize` that writes `"<redacted>"` for a value: rejected, the rendering would then differ between two references and hide which variable a node reads.
