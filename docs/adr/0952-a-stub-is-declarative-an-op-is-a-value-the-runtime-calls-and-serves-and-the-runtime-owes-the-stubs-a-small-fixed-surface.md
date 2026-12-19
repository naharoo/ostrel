# 0952. A stub is declarative: an op is a value the runtime calls and serves, and the runtime owes the stubs a small fixed surface

- Status: Accepted
- Date: 2026-12-19

## Context

The Rust stub writes, per op, a call type, a handle, a decoder, a dispatcher and the key check, because a generic runtime cannot name an op's types in Rust without a macro. Java, TypeScript and Python can: their runtimes are generic over the message types, and writing the call lifecycle three more times into every contract would put protocol behaviour in generated code, where the conformance harness cannot reach it and a fix needs every contract regenerated. [Rule 1 of M9](../milestones/M9.md) makes the Rust SDK the reference for behaviour, not for the shape of its code.

## Decision

A foreign-language stub holds **declarations and thin typed methods**, and nothing that decides a protocol behaviour:

- each op is one value, `Op`, built by the factory of its exchange pattern (`unary`, `broadcast`, `requestStream`, `streamRequest`, `channel`) from its id, the content hash of the contract, the full name of its request type, the codecs of its messages and the decoder of its declared errors, then marked by what the contract says of it: delivery at least once, a key a stub gives (`keyedByRequest`) or generates (`generatingMissingKey`), a key field and its emptiness test, a group the caller names, deprecation;
- the runtime owns the call: it checks the key field before anything is sent and fails locally `INVALID_ARGUMENT` with `executed` `NO`, sets the descriptor hash and the request type name on every call, reuses a generated key on resubmission, applies the options, and names the op in an attach;
- the typed methods (blocking and asynchronous calls, start and attach, branches and collect, the three streams, the handler interface and its entries) only pick the runtime entry point of the op's shape.

The Java surface the stubs call, which `sdks/java` implements (package `io.github.naharoo.ostrel.sdk`): `Runtime.require(String range)`; `Op` with the factories and modifiers above and `Op.unary(id, contentHash, requestTypeName, Parser<Req>, Parser<Res>, ErrorDecoder<E>)` (the same arguments for each factory); `ErrorDecoder<E>` (`Optional<E> decode(String typeName, byte[] payload)` throwing `InvalidProtocolBufferException`); `DeclaredReply` (`typeName()`, `payload()`); `CallOptions.none()`; `CallException.declared(ErrorDecoder<E>)`; `Ostrel` with `call`, `callAsync`, `start`, `attach`, `branches`, `collect`, `requestStream`, `streamRequest` and `channel` (the last two with an optional first item); `CallHandle`, `Attachment`, `Branches`, `Collected`, `ServerStream`, `ClientStream`, `BidiStream`, `CallId`, `Ctx`, `Incoming`, `Sender`; `Handlers.forContract(contentHash, descriptorSet, HandlerEntry...)` and `HandlerEntry.unary|requestStream|streamRequest|channel(op, method)`; `HandlerException`. The TypeScript and Python surfaces are recorded with their emitters.

## Consequences

The three runtimes can fix a protocol behaviour once. A stub is a few hundred lines per contract. The runtimes (9d, 9e, 9f) implement this surface and compile the goldens, which is where a mismatch between a golden and a runtime shows; until they exist a golden is checked for syntax and for the text its tests pin, not compiled against a runtime. A contract's op that no runtime entry point serves cannot be written: a new exchange pattern needs a new factory in all three runtimes and in the emitters.
