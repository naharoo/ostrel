# 0149. A generated client is built infallibly from checked literals

- Status: Accepted
- Date: 2026-12-07

## Context

`new` returned a `Result` because op ids were parsed at construction.

## Decision

`OrdersClient::new(&Client) -> Self` builds each op id with `ostrel_sdk::op_id!`, re-exported with `content_hash!`. An op id the contract could not carry is refused when the contract is read, with the exact `ContractError`, so a stub that is written always compiles. `CONTENT_HASH` stays a string the runtime checks when handlers are built.

## Consequences

- Amends [0081](0081-rust-codegen-protoc-gen-ostrel.md) on the client constructor.
