# 0393. An inline client-secret hash is rendered as a digest of it, never as itself

- Status: Accepted. Amends [0381](0381-the-config-tree-serialises-with-the-key-names-it-is-read-with-and-a-secret-as-its-reference.md)
- Date: 2026-12-15
- Relation: Amends [0381](0381-the-config-tree-serialises-with-the-key-names-it-is-read-with-and-a-secret-as-its-reference.md)

## Context

[ADR 0381](0381-the-config-tree-serialises-with-the-key-names-it-is-read-with-and-a-secret-as-its-reference.md) wrote an inline client-secret hash as it was set, on the ground that a hash is not a secret. `GET /config` (admin) serves the canonical rendering, while `GET /clients` is built on the rule that no hash leaves the node. A stolen admin token would hand over every inline argon2id hash to attack offline.

## Decision

An inline `hash` of `auth.client.clients[].methods.client_secret` is rendered as `inline:sha256:` and the lowercase hex of the SHA-256 of the PHC string. The config hash still changes when the hash does, and nothing guessable is served. A value that already starts with `inline:sha256:` renders as itself, so the rendering of a rendering is the same bytes. A reference (`hash_env`, `hash_file`) is written as before. The planted-secret test plants an inline hash and finds the PHC string, and its salt, neither in the canonical bytes nor in the answer.

Clients loaded from `auth.client.clients_files` are in neither the document nor the hash: only the glob is. Two nodes whose files differ report one config hash. That is recorded as a question for the maintainer in `DEFERRED.md`.

## Consequences

The rendering of a config with an inline hash does not parse back to an equal config: it reads back as the marker. The round-trip tests of such a config assert that the rendering renders to itself. A node never loads a rendering, so nothing else depends on it.
