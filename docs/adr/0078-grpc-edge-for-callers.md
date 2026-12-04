# 0078. The gRPC edge for callers: frames, statuses and the shape of the Gateway service

- Status: Proposed
- Date: 2026-12-04

## Context

[§23](../spec/23-edge-grpc.md) makes the gRPC listener serve Ostrel's own `Gateway` service, with the outcome
of a call in a `Final` frame and the gRPC status reserved for the protocol itself. The caller-facing half of
it — `Invoke`, `Attach`, `Cancel`, `GetCall` — is the first listener of the data plane, so this work package
also creates the scaffolding the responder-facing `Session` inherits.

A driving adapter holds no business rules ([§3.4](../spec/03-architecture.md)): every rule a call passes lives
in `ostrel-core`, which the edge translates frames into and results back out of. That leaves a set of
questions the spec marks `[SD]` or does not answer, and two the shape of `ostrel-core` forces:

- the content of the `Moved` frame a draining node sends ([§6.5](../spec/06-deployment-runtime.md)) and the
  listener's maximum message size (`[SD: 32 MiB]`, [§23.3](../spec/23-edge-grpc.md)) have no configuration key;
- `Invoke` and `Attach` carry every refusal in a frame, but `Cancel` and `GetCall` are unary, and the spec
  gives no mapping from a `RejectReason` to a gRPC status for them;
- `CancelResponse` carries a `CallStatus`, which the `CancelResult` of
  [§19](../spec/19-backend-abstraction.md) does not describe;
- `AttachHeader.timeout` has no stated range, and `Attachments::attach` takes a `Duration`, which cannot be
  negative;
- the edge may not depend on `ostrel-backend` ([`dependency-rules.toml`](../architecture/dependency-rules.toml)),
  yet `ostrel-core`'s public errors and lookups carry its types;
- the `Gateway` trait generated from the proto is one trait with five methods, so the caller-facing RPCs and
  the Session are implemented on one type.

## Decision

**The edge translates and decides nothing about a call.** Every refusal of a call comes from
`ostrel-core`: the edge calls the admission with the header's own values, and turns `AdmissionError` and
`CallRefused` into frames through their own `outcome()`. The metadata rules
([§23.3](../spec/23-edge-grpc.md) rule 5) are the admission's: the header's entries reach it unchanged, and a
reserved or oversized entry comes back as `REJECTED/INVALID_ARGUMENT` — the spec's "never forwarded" is a
refusal in `ostrel-core`, not a silent drop at the edge. A user token a request names likewise reaches the
rule that refuses it rather than being refused twice.

**The use cases are functions, not a trait.** `CallUseCases` holds one function per use case of the call
lifecycle (`admit`, `attach`, `poll`, `look_up`, `cancel`), which the composition root binds to
`ostrel-core`. The listener therefore holds neither the Backend nor the node's configuration, and its tests
need neither; the ports stay `Backend`, `Clock` and `KeyProvider`.

**`Final` is the last frame and the RPC completes `OK`** ([§23.3](../spec/23-edge-grpc.md) rule 4), including
for a call that failed: a conversation writes its frames into a channel whose end closes the stream. Only the
client's own mistake fails an RPC: a first frame that is not the header, a frame other than `cancel` or
`detach` after a request-response call was accepted, a frame that names no call id, and a cancel reason longer
than a call keeps, each `INVALID_ARGUMENT`. A caller that cannot authenticate is refused `UNAUTHENTICATED`
before a frame is read, so nothing reaches the core.

**A reject reason maps to one status code**, for the RPCs that answer with a status rather than a frame:
`UNAUTHENTICATED` → `UNAUTHENTICATED`, `PERMISSION_DENIED` → `PERMISSION_DENIED`, `INVALID_ARGUMENT` →
`INVALID_ARGUMENT`, `NOT_FOUND` → `NOT_FOUND`, `PAYLOAD_TOO_LARGE` → `RESOURCE_EXHAUSTED`, `UNSUPPORTED` →
`UNIMPLEMENTED`, and `POLICY_INVALID`, `INCOMPATIBLE_CONTRACT` and `SDK_UNSUPPORTED` → `FAILED_PRECONDITION`.
An internal refusal is `INTERNAL` with the generic detail, and what was wrong with the record stays in the
node's log with the call id ([§12.6](../spec/12-outcomes.md)).

**A cancel answers where the call stands after it.** `Cancel` requests the stop and then reads the call,
through the same translation `GetCall` uses, rather than inferring a state from `CancelResult`: every field of
the answer comes from the record. A party the attach rule refuses is answered `NOT_FOUND` even when its cancel
was carried out, which tells it nothing it did not already know, and the cancel still happened. A cancel by
idempotency key is refused `UNIMPLEMENTED`, by the name of what it needs: deduplication, which the core loop
does not have.

**A `Moved` frame carries the reason `DRAINING`**, the same word [§6.5](../spec/06-deployment-runtime.md)
gives the `GoAway` of a draining node, and the stream then closes `OK`. The drain is a switch the composition
root holds and every open call stream watches; a node whose switch is gone counts as draining, because only
its teardown drops it.

**The listener's maximum message size is a constant of the crate**, 32 MiB for both directions, until
`listeners[]` grows a key for it. **`housekeeping.invoke_keepalive_interval`** already exists and is what the
`Keepalive` frame of an open call stream follows.

**An attachment timeout that is not positive is refused** `REJECTED/INVALID_ARGUMENT`, with the admission's
own reason for a caller timeout of zero; an absent timeout asks for the call's own, which the attach rule
tightens anyway.

**`ostrel-core` re-exports the Backend types its own API carries**: `CancelReason`, `CancelReasonError`,
`CallState`, `TtlError` and `UnsupportedFeature`, next to the `CancelResult` it already did. A crate that may
not depend on `ostrel-backend` can otherwise neither build the input of `cancellation::cancel` nor read the
`CallRefused` it answers.

**One `GatewayService` implements the generated trait.** It holds the use cases, the authentication of
callers, the drain signal, the node id and the keepalive interval; `server()` wraps it with the message-size
limits. Until the Session is served, `session` is refused `UNIMPLEMENTED` by name.

## Consequences

The listener is testable without a Backend, a registry or a contract: a test binds the five functions to
answers and reads the frames. The cost is that a call's rules cannot be tested through the edge — they are
tested where they live — so the edge's tests assert the translation and nothing else.

Keeping the whole protocol's refusals in one place means a reader finds every exact message the wire carries
in `gateway::status`. The streaming exchange patterns stay out by two independent rules: the admission refuses
an op that is not request-response, and an `item`, `credits` or `half_close` frame is refused as a protocol
violation, so neither can be served by accident when the other changes.

Answering a cancel from a second read costs one Backend read per cancel and makes the answer of a party that
may cancel but not attach `NOT_FOUND`. Both are acceptable while `CancelResult` describes no state; a
`CancelResponse` built from the cancel alone would have to invent one.

The message-size limit cannot be configured per listener yet, which an operator serving payloads near the cap
will notice; the constant is the one place to change when the key arrives.

## Alternatives considered

**A trait for the call lifecycle** instead of function fields: rejected, the ports are `Backend`, `Clock` and
`KeyProvider` and a listener needs no fourth.

**Answering a `CancelResponse` from the `CancelResult` alone**: rejected, it would mean inferring a
`CallState` and a cancel flag the result does not carry.

**Refusing a malformed `call_id` with a `Final` frame** rather than `INVALID_ARGUMENT`: rejected, a value that
is not a call id is a mistake no SDK makes, which [§23.1](../spec/23-edge-grpc.md) counts among the protocol
violations, and answering it as a call's outcome would need a reject reason the core does not produce.

**Serving the gateway over `tonic::transport`**: not needed here. The generated server is a `tower` service,
which the composition root serves with the stack it already uses for the OAuth routes of the same port.
