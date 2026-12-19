# 0964. The Java runtime follows the codegen contract where it and the first surface differ, and the gateway proto is copied as it is

- Status: Accepted
- Date: 2026-12-19

Amends [0961](0961-the-java-sdk-generates-its-wire-messages-from-a-copy-of-the-gateway-proto-without-the-reservation-protoc-refuses.md) and [0963](0963-the-java-runtime-surface-a-stub-calls-is-pinned-here-signature-by-signature.md).

## Context

[0961](0961-the-java-sdk-generates-its-wire-messages-from-a-copy-of-the-gateway-proto-without-the-reservation-protoc-refuses.md) recorded a temporary rewrite: protoc refused `reserved "attributes";` beside a field of that name in `Identity`. The proto is corrected at its source and a test compiles every proto of the tree under protoc.

[0963](0963-the-java-runtime-surface-a-stub-calls-is-pinned-here-signature-by-signature.md) pinned the runtime surface from the first golden. [0952](0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md) and [0953](0953-a-stub-generated-for-another-runtime-fails-at-the-first-point-its-language-binds-it-to-the-runtime.md) are the codegen's contract and were written after it, and they disagree with it in four places.

## Decision

The Gradle copy of `gateway.proto` adds the two Java options and changes nothing else; 0961 is superseded in what it decided and kept only as the record of why a rewrite existed.

Where 0963 and 0952 disagree the runtime changes, in one direction: **0952 and 0953 win**, because a stub is generated against them and a runtime that diverged would have to be regenerated against.

| Point | 0963 said | The runtime now has (0952, 0953) |
|---|---|---|
| The exception of a range mismatch | `RuntimeVersionException` | `IncompatibleRuntimeException`, unchecked, naming both versions |
| The option carrier | immutable, each member returns a carrier | immutable, built by `CallOptions.builder()` whose members are `onBehalfOf`, `timeout`, `metadata`, `targetGroup`, `idempotencyKey`, `onProgress` and `build()`; `CallOptions.none()` is the empty one |
| The key-field predicate | answers whether the field is *absent* | `keyField(String path, Predicate<Req> isEmpty)`: true when the key field is empty. Both say the same of a missing field; the name is 0952's |
| Key modifiers | `keyedByRequest()`, `keyField(..)` | adds `keyedByHeader()` and `generatingMissingKey()` |

Everything else of 0963 stands: the blocking `call` safe on virtual threads, `CallException` unchecked, the key-field seam as a predicate, and the single read of `Op.targetsGroup()`.

## Consequences

A stub compiles against the runtime as 0952 describes it. 0963 stays as the record of the first surface.
