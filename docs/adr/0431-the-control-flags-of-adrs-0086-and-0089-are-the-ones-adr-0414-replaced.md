# 0431. The control flags of ADRs 0086 and 0089 are the ones ADR 0414 replaced

- Status: Accepted. Amends [0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md), [0089](0089-testkit-an-embedded-node-a-test-starts-and-drops.md)
- Date: 2026-12-15

## Context

[ADR 0414](0414-the-contract-subcommands-take-the-specs-names-and-share-one-control-client-and-one-token-source.md)
replaced `--control` and `OSTREL_CONTROL_TOKEN` of `ostrel contract` with `--server` and `OSTREL_TOKEN`, and its
Status amends only [ADR 0082](0082-the-binary-and-what-a-node-does-to-start-and-to-stop.md). ADR 0086 (a dev node's
control port, `ostrel contract push --control`) and ADR 0089 (the embedded node's `push`) still name the old
flag and variable.

## Decision

- 0086 and 0089 are read with `--server` for `--control` and `OSTREL_TOKEN` for `OSTREL_CONTROL_TOKEN`, as ADR
  0414 decided; their other content stands.
- ADR 0414's scope is extended to them by this ADR, and each is linked to it from its Status line.

## Consequences

- A reader of 0086 or 0089 finds the replacement from their Status lines.
