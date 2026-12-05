# 0083. SDK interruptions for a call it never sent and a result it cannot read

- Status: Accepted
- Date: 2026-12-04

## Context

[§30.6](../spec/30-sdks-codegen.md) says a generated stub refuses a call whose `key_field` is empty with a local `INVALID_ARGUMENT`, before anything is sent. In `ostrel-sdk` that is a `CallError::Ostrel(Failure)`, and a generated stub could not build one: the constructors of `Failure` were crate-private and `Interruption`, the glossary's reason an SDK stood in for Ostrel when no `Final` frame reached the caller, had no variant for a call the SDK refused itself. [ADR 0081](0081-rust-codegen-protoc-gen-ostrel.md) worked around it with two generated types, `MissingIdempotencyKey` and `UnreadableResult`, and refused to route either through `CallError::App`: `CallError::executed` answers `YES` for `App`, and a call that was never sent did not execute, so a caller that believed it did could skip a repeat it is entitled to.

The same gap hid a second one. A stub also meets results it cannot read: an error type the op does not declare ([§12.4](../spec/12-outcomes.md)), an error payload or a response that does not decode as the type the caller's revision of the contract names. The node validates results against *its* snapshot of the revision; the caller's stub is compiled against another, so only the stub can see these.

## Decision

1. **Three `Interruption` variants**, each fixing one triple through `Failure::interrupted`, which stays the one home of what a caller may conclude from an interruption:

   | Variant | Outcome | Detail code | Executed |
   |---|---|---|---|
   | `InvalidRequest { detail }` | `REJECTED` / `INVALID_ARGUMENT` | none | `NO` |
   | `UnreadableResponse { reason }` | `INTERNAL` | `INVALID_RESPONSE` | `YES` |
   | `UndeclaredError { type_name }` | `RESPONDER_FAILED` | `UNDECLARED_ERROR` | `YES` |

   `NO` is true only for a call that was never sent, as `Unauthenticated` is. The other two are `YES` because they are read from a `Final` frame that already said the handler returned, `OK` or a non-retryable `APP_ERROR`, which [§12.5](../spec/12-outcomes.md) counts as executed. `UNKNOWN` would be true only if nothing proved the handler ran, and would invite a repeat of a call that did.

2. **An interruption, not a third `CallError` variant.** `CallError` stays at the two variants [§30.6](../spec/30-sdks-codegen.md) names, so no generated stub and no hand-written `match` grows an arm, and the caller's two questions stay two: did the op declare this error (`App`), or did the call end some other way, which `Failure` answers with an outcome, an `executed` and, when the sdk decided it, the `Interruption` that did (`Ostrel`). A third variant would make "the call never ran" a sibling of "the op's own error", and every caller would have to decide for each of them what to conclude about `executed`; as an interruption the table above is that decision, made once.

3. **`Failure::interrupted` is made public, with no narrower `Failure::local`.** The two would take the same argument and do the same thing; a second name would only suggest a distinction the type does not have. Every `Interruption` the sdk itself raises already goes through it, and what it builds cannot claim more than its variant fixes: the triple comes from the variant, never from the caller.

4. **`InvalidRequest` carries a detail and no detail code.** [§12.3](../spec/12-outcomes.md) names no detail code for `INVALID_ARGUMENT`, and the gateway's own admission rejections of the same reason carry none; a stub that invented one would make the same refusal read differently depending on who made it.

5. **`UnreadableResponse` carries the decoder's message, not its error.** The sdk carries payloads as bytes and has no codec, so there is no error type for it to hold, and a dependency on `prost` for one field would couple a runtime that is codec-agnostic to one codec. A message also keeps `Interruption` comparable, which every test of it relies on. The cost is a source chain that ends at the interruption.

6. **`UnreadableResponse` is `INTERNAL`, not the node's `RESPONDER_FAILED`.** The node ends a call `RESPONDER_FAILED/INVALID_RESPONSE` when the responder's reply fails the *node's* validation, which blames the responder. Here the node accepted the result and only the caller's revision cannot read it; sending the caller to the responder's logs would be wrong, and `INTERNAL` is what the sdk already answers when it cannot make sense of the gateway's frames. It shares the detail code so a caller that filters on `INVALID_RESPONSE` still finds it. The `executed` differs from [§12.2](../spec/12-outcomes.md)'s `INTERNAL` row on purpose, for the reason in 1.

7. **An error the responder marked retryable still reports `YES` when undeclared.** `DeclaredError` keeps the responder's `retryable` flag but not the `executed` of its outcome, which [§12.2](../spec/12-outcomes.md) makes `NO` for a retryable `APP_ERROR`. `YES` can only keep a caller from a repeat it might have made, never cause one.

### The generated stubs

8. **The key-field check moves back to the moment the call is awaited**, and answers `CallError::Ostrel` built from `InvalidRequest`. [§30.6](../spec/30-sdks-codegen.md)'s wording is met exactly, `MissingIdempotencyKey` disappears and each client method answers its call builder, not a `Result`. The call's doc says what awaiting it answers when the key is empty, since that is no longer in the method's signature.
9. **An op's error union holds exactly its declared errors**, an empty enum for an op that declares none. The caller side no longer adds a variant of its own, so **the same generated union serves a responder**: the handler trait of [§30.7](../spec/30-sdks-codegen.md) returns it, and an error an op does not declare cannot be written. `UnreadableResult` disappears; its three cases are the two interruptions above.

## Consequences

- Every way a stub can fail to give a caller what it asked for now ends in `CallError::Ostrel(Failure)` with an `executed` that is true, and `CallError::App` means only what the op declared.
- This amends [ADR 0081](0081-rust-codegen-protoc-gen-ostrel.md), whose decisions on `MissingIdempotencyKey` and `UnreadableResult` are removed, and extends the table of [ADR 0080](0080-rust-sdk-caller-runtime.md).
- A caller that matched on `Unreadable` has nothing to match; nothing was released, which is why this was done before the first release.
- The spelling of `INVALID_RESPONSE` and `UNDECLARED_ERROR` is now in `ostrel-core` and in `ostrel-sdk`. A client crate cannot depend on a domain crate; the natural shared home is `ostrel-proto`, which holds no detail codes today.
- Nothing yet runs a generated stub against a node: the golden stub is compared as text and compiled by `ostrel-testkit`. What a stub answers to a key it finds empty or a payload it cannot decode is pinned in the sdk by the triple of each interruption, and in the generator by the text it writes.

## Alternatives considered

- **A third `CallError` variant** (`Local(Failure)`), rejected in 2.
- **`CallError::App` for an unreadable result**, rejected by [ADR 0081](0081-rust-codegen-protoc-gen-ostrel.md) for the unsent call and kept rejected for the others: an unreadable result is not an error the op declares.
- **Keeping `MissingIdempotencyKey` as a compile-time-visible refusal.** It made the check compulsory to handle, at the price of a signature that [§30.6](../spec/30-sdks-codegen.md) does not describe and a type every contract's stub declared.
- **`Failure::local(Interruption)`**, rejected in 3.
