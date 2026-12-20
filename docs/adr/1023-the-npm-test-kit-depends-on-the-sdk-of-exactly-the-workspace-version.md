# 1023. The npm test kit depends on the SDK of exactly the workspace version

- Status: Accepted
- Date: 2026-12-19

## Context

A `*` range in the test kit resolves to any SDK version.

## Decision

`@naharoo/ostrel-testkit` depends on `@naharoo/ostrel-sdk` at the exact workspace version, which `scripts/sdk-versions.sh` checks together with the dependency of each published crate on `ostrel-gateway-proto`. The tarballs carry `dist` without tests or maps, the README and the licence copied at pack time.

## Consequences

A version bump edits one more line, and a script check says which.
