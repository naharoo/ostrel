# 0645. The config hash covers the loaded clients as digests, and means the same config at the same version

- Status: Accepted. Amends [0380](0380-the-config-hash-is-the-sha-256-of-the-canonical-rendering-of-the-effective-config.md)
- Date: 2026-12-17

## Context

Two questions of M6 were left to the maintainer. `auth.client.clients_files` names files whose clients are in
neither `GET /config` nor the hash, so two nodes with different client files reported one hash (ADR 0393 renders
an inline secret hash as a digest). And the canonical rendering applies every default (ADR 0380), so a version
that adds a key with a default changes the hash of an unchanged file.

## Decision

- **The hash covers the clients the node loaded.** After client auth is built, the rendering gains a
  `loaded_clients` member, an object from client id to `sha256:` and the hex of the SHA-256 of the canonical
  rendering of that client's entry (inline or from a file, a secret hash as in ADR 0393). A node with no client
  registry adds nothing, and a config with none has the rendering it had. The digest names a client's entry and
  holds none of it.
- `GET /config` serves the rendering with this member, since it serves the bytes the hash is of.
- **The meaning across an upgrade is documented, not changed.** The hash is the identity of the effective
  config of one version of the binary. During a rolling upgrade that adds a key with a default, nodes of two
  versions report two hashes for one file; that is the hash saying the effective configs differ (one has the
  key), and it is not a divergence of the file. An operator compares hashes among nodes of one version. The
  alternative, a hash of only what the file set, cannot tell a file whose explicit value equals a default from
  one that omits it, and would hide a default that changed.
- Adding `node.ready_grace` and `loaded_clients` changed the pinned hash of the fixed config of the tests, which
  is how the first consequence shows.

## Consequences

- A divergence of two client registries is visible as two hashes.
- The digest covers an entry as it is written; a client whose secret is rotated in its file has a new digest.
