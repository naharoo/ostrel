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

## Obligations of the stages still to come

Where the Rust runtime puts a `BTreeSet` or `BTreeMap` on the wire, the order is part of the contract and the Java runtime reproduces it explicitly; a hash-based collection never feeds the wire.

- **The ops of a registration** go in the order of `OpId`'s `Ord`, which compares the package as a whole string, then the service, then the method. A sort by the whole `package.Service/Method` string and a sort by the three components differ where one is a prefix of another (`a.b.v1.Svc` and `a.b.v1.Svc2`, the packages `a.b` and `a.bc`), so the comparator is built from the components, and its test uses three or more ids that are neither sorted nor reversed and include such a prefix pair. Removing the sort, reversing it and changing the comparator are each a mutation the test must kill; swapping the container alone proves nothing.
- **The labels, the attributes and the metadata** a responder sends are ordered by the whole name, the order of the `BTreeMap<String, _>` they come from. The metadata of a call header already is (`CallRequestTest` pins it with names that are prefixes of one another).
- **An item sent again** after a break reuses the bytes it was first serialised to, because the node recognises a repeated `(seq, payload_hash)` by the bytes it receives and a serialisation of a map field is not byte-stable across runs.

The protobuf maps of the Gateway proto are not signed, MACed or hashed as serialised by any SDK: the node hashes its own deterministic re-encoding of a request for dedup, and computes the hash of a descriptor set itself. The order of a proto map on the wire is therefore not a contract; the orders above are the ones the SDK chooses and the harness can see.

## Consequences

A stub compiles against the runtime as 0952 describes it. 0963 stays as the record of the first surface.
