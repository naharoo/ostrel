# 1312. The PgBouncer tests use the edoburu image pinned to a release

- Status: Accepted
- Date: 2026-12-24

## Context

Transaction pooling is a supported deployment and must be tested against a real PgBouncer.

## Decision

The tests run `edoburu/pgbouncer:v1.25.1-p0` (the binary reports 1.25.2), configured by its environment: `POOL_MODE=transaction`, `MAX_PREPARED_STATEMENTS` above zero and `AUTH_TYPE=scram-sha-256`. The tag is pinned so a run is repeatable; the project publishes no official image.

## Consequences

Raising the version is a deliberate change to the test support.

## Alternatives considered

An unpinned tag: a new release could fail the suite without any change of ours.
