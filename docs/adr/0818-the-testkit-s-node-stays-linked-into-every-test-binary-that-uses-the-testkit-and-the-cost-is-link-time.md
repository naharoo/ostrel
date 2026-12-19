# 0818. The testkit's node stays linked into every test binary that uses the testkit, and the cost is link time

- Status: Accepted
- Date: 2026-12-19

## Context

The contract fixtures are a crate of their own (`ostrel-contract-fixtures`, which holds no node), so a crate that needs only a contract no longer links the testkit. What stays: every `just` recipe builds `--workspace --all-features`, which turns the testkit's `node` feature on for the one unified build, so a test binary that uses the testkit for its fake issuer (`oidc`), its collector or its fake KMS still links the node.

## Decision

- Accepted as permanent. The gate builds the workspace as one, so every crate is checked with the features the tests of the others turn on, in one build; building per crate would multiply the builds, and moving the three doubles out of the testkit's crate would split a coherent crate to save link time. The shipped binary is built apart, by `just release-check`, with none of them.
- The cost is link time and disk in the gate. The row is deleted.

## Consequences

Test binaries of the doubles' users are larger and link slower than they need. No behaviour depends on it.
