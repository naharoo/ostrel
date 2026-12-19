# 0910. The example contracts live in proto/examples, which no language owns

- Status: Accepted
- Date: 2026-12-19

## Context

The shared example contracts (`acme.orders.v1` and its siblings) were in `crates/ostrel-codegen/contracts/`, read by `ostrel-contract-fixtures` at build and by the codegen goldens. [Spec §31](../spec/31-milestones.md) asks M9 for shared example contracts that every language's fixture uses; a Java, TypeScript or Python build that reads a path under a Rust crate's source tree belongs to that crate.

## Decision

The contracts, move to **`proto/examples/`**, beside `proto/ostrel/`, keeping their relative layout (`proto/examples/acme/orders/v1/orders.proto`, and the other directories as they were); the ones kept to show a next revision of them (`contracts_next`) move to **`proto/examples-next/`**, a root of their own so that a contract and its next revision never share an import root. `ostrel-contract-fixtures/build.rs`, the codegen goldens test and every other reader name the new path; the stale comment in the fixtures' build script that says a Broadcast op is refused goes with the move, since codegen emits Broadcast and streaming stubs. The move changes no byte of any contract, so no content hash changes and every existing test passes unchanged.

## Consequences

Every language's build reads the same files from a neutral path. The Rust crates keep no copy.
