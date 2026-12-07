# 0137. The detail codes live in ostrel-proto, and an op id or content hash literal is checked at build time

- Status: Accepted. Amends [0081](0081-rust-codegen-protoc-gen-ostrel.md)
- Date: 2026-12-07

## Context

`INVALID_RESPONSE` and `UNDECLARED_ERROR` were spelled in `ostrel-core` and in `ostrel-sdk`, and a node and an SDK must agree on them. [§30.5](../spec/30-sdks-codegen.md) shows `OrdersClient::new(&ostrel)` with no `Result`, while a validated `OpId` and `ContentHash` can only be built by parsing.

## Decision

The two codes are constants of `ostrel_proto::detail_code`, and both crates use them; both already depend on `ostrel-proto`.

`ostrel_proto::op_id!("…")` and `ostrel_proto::content_hash!("…")` yield an `OpId` and a `ContentHash` from a literal. The macro checks the literal in an inline `const` block with `OpIdLiteral::of` and `ContentHashLiteral::of`, which are `const fn` and return `None` where the parser refuses the text, so a literal that is not valid stops the build and nothing can panic at run time on user input. The validators repeat the rules of the parsers, and a property test pins that both accept exactly the same texts. `op_id!(literal "…")` yields the checked `OpIdLiteral` in a `const` context.

## Consequences

Code generation uses the macros so that a generated client's `new` needs no `Result`; that change belongs to the handler-trait stage. This amends [0081](0081-rust-codegen-protoc-gen-ostrel.md), where `OrdersClient::new` returns `Result<Self, OpIdError>`. A rule of `OpId` or `ContentHash` changed in one place and not the other fails the agreement test.
