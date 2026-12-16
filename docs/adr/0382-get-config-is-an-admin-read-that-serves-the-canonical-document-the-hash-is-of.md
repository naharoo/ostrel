# 0382. `GET /config` is an admin read that serves the canonical document the hash is of

- Status: Accepted
- Date: 2026-12-14

## Context

[§29.1](../spec/29-control-plane.md) lists `GET /config`, admin, "effective config, secrets redacted, config hash". The config shows the names of environment variables and paths of files, and which listeners, issuers and roles a node trusts.

## Decision

`GET /api/v1/config` is gated on the `admin` role like `GET /audit`; an operator or viewer is refused 403 and the refusal is audited by the gate. It answers `{"config": <the canonical document>, "hash": "sha256:..."}` with content type `application/json`, where `config` is the bytes of the canonical rendering ([ADR 0380](0380-the-config-hash-is-the-sha-256-of-the-canonical-rendering-of-the-effective-config.md)) spliced in as they are and not parsed and written again, so the document served is exactly what the hash is of. The key names inside `config` are the config file's (snake_case), not the camelCase of the other answers, because the document is the config. The node binds the read as a closure over the `CanonicalConfig` it rendered at start, like the other reads.

## Consequences

An administrator can recompute the hash from the served bytes. The answer is the config of the node that answers, which two nodes of one cluster share unless their configs differ, and then the hashes tell.

## Alternatives considered

Viewer access: rejected, the config names the files and variables behind the secrets. Re-serialising `config` through the Admin API's camelCase bodies: rejected, it would not be what the hash is of.
