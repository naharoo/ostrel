# 0149. A generated client is built infallibly from checked literals

- Status: Accepted. Amends [0081](0081-rust-codegen-protoc-gen-ostrel.md)
- Date: 2026-12-07

## Context

`new` returned a `Result` because op ids were parsed at construction.

## Decision

`OrdersClient::new(&Client) -> Self` builds each op id with `ostrel_sdk::op_id!`, re-exported with `content_hash!`. An op id the contract could not carry is refused when the contract is read, with the exact `ContractError`, so a stub that is written always compiles. The handler side is built the same way: `Handler::for_op` takes an `op_id!` and `Handlers::for_contract` a `content_hash!`, so generated code cannot meet `HandlersError::OpUnreadable` or `ContentHashUnreadable`, which remain for the hand-written callers of `Handler::of` and `Handlers::new`. The public string constant `CONTENT_HASH` stays beside them, as the text a responder registers the contract by.

## Consequences

- Amends [0081](0081-rust-codegen-protoc-gen-ostrel.md) on the client constructor.
