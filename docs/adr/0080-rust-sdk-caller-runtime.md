# 0080. The Rust SDK's caller runtime: what it never resubmits, and the waits it makes

- Status: Accepted. Amended by [0134](0134-the-wire-changes-of-the-reliability-milestone-are-made-once.md), [0151](0151-a-call-with-a-key-is-submitted-again-after-a-break-before-acceptance-at-most-four-times-within-the-callers-timeout.md), [0924](0924-a-call-no-sending-of-which-reached-a-node-ends-unavailable-and-not-executed.md)
- Date: 2026-12-04

## Context

`ostrel-sdk` is the one crate of this repository that is a library for other people: the runtime a Rust
caller reaches Ostrel through, and what the generated clients of `protoc-gen-ostrel` are written against.
The dependency rules put it in the client layer on `ostrel-proto` alone
([`dependency-rules.toml`](../architecture/dependency-rules.toml)), so none of the gateway's own rules are
available to it: it speaks the wire of [§23](../spec/23-edge-grpc.md) and nothing more.

[§30.1](../spec/30-sdks-codegen.md)–[§30.5](../spec/30-sdks-codegen.md) describe the runtime,
[§17.4](../spec/17-cancellation-detach-attach.md) the transparent re-attach and
[§6.6](../spec/06-deployment-runtime.md) the keepalives. They leave open, or leave to the sdk, everything
below. The caller half of a `[SD]` here is not a detail: a wrong choice either loses a caller's result or
runs its op twice.

## Decision

**Nothing is resubmitted, ever.** [§30.4](../spec/30-sdks-codegen.md) and
[§17.4](../spec/17-cancellation-detach-attach.md) allow a resubmission only of a call that carries an
idempotency key, which attaches through its dedup record. The core loop has no deduplication, so `Call`
carries **no idempotency key at all** and the runtime has no code that opens a second `Invoke` stream:
`Client::start` opens one, and the only recovery it has is `CallHandle`, which exists only after an
`Accepted` frame and recovers by `Attach` on the call id that frame carried. A stream that broke before
`Accepted` therefore has nothing to attach by and nothing to resubmit with, and the caller is told
`UNAVAILABLE` with `executed: UNKNOWN` — never `NO` — because the node may have admitted the call already.
That holds for every way the submission can end without an `Accepted`: the rpc refused, the stream closed,
the stream silent, and a `Moved` of a draining node. The key-based resubmission arrives with deduplication.

**One `Failure` says what a caller may conclude.** Every failure a caller sees carries the outcome code, the
`executed`, the reject reason, the detail and the attempts, whether a `Final` frame of the gateway decided it
or the sdk stood in for one. `Failure::interrupted` is the single home of the second case, and each
interruption fixes exactly one triple:

| Interruption | Outcome | Executed |
|---|---|---|
| the stream broke before `Accepted` | `UNAVAILABLE` | `UNKNOWN` |
| the sdk could not re-attach | `UNAVAILABLE` | `UNKNOWN` |
| the deadline passed while re-attaching | `DEADLINE_EXCEEDED` | `UNKNOWN` |
| the gateway broke the call protocol | `INTERNAL` | `UNKNOWN` |
| the caller has no access token | `REJECTED/UNAUTHENTICATED` | `NO` |
| the sdk refused the request before sending it | `REJECTED/INVALID_ARGUMENT` | `NO` |
| the result the responder sent cannot be read | `INTERNAL`, detail code `INVALID_RESPONSE` | `YES` |
| the responder reported an error the op does not declare | `RESPONDER_FAILED`, detail code `UNDECLARED_ERROR` | `YES` |

The last three rows are [ADR 0083](0083-sdk-interruptions-for-unsent-calls-and-unreadable-results.md)'s. Only the two that never sent the call are `NO`. A failed call still arrives as a `Final` frame on an rpc that
completed `OK` ([§23.1](../spec/23-edge-grpc.md)), and a non-OK status is a transport or protocol failure;
the two never mix, because the first produces a `Completion` and the second an interruption.

**The reconnect backoff is full jitter over a doubling window, per call.** The nth consecutive failure of one
call's streams waits a duration drawn uniformly at or below `min(100 ms · 2^(n−1), 10 s)`, which is
[§30.4](../spec/30-sdks-codegen.md)'s `100 ms → 10 s, full jitter`. The window **does not reset** while one
`result()` waits: a node that accepts a stream and drops it at once would otherwise be hammered at 100 ms
forever, and the loop is bounded anyway. The randomness is a function the backoff is built with, as group
selection's draw is, and a draw that answers more than its window is bounded by it, so no draw and no failure
count can wait past 10 s.

**The call's own deadline bounds every wait.** A re-attach asks for the time remaining to the original
deadline ([§17.4](../spec/17-cancellation-detach-attach.md)) in `AttachHeader.timeout`, waits at most that
long before trying, and gives the `Attach` rpc no longer than that to answer — that is the re-attach's own
timeout, rather than a constant of its own: a caller has already said how long it is willing to wait. Once
nothing is left, the sdk reports `DEADLINE_EXCEEDED` with `executed: UNKNOWN` itself; the call's result stays
readable with `call_status` while the gateway retains it.

**A re-attach tries again only on a status a later attempt may pass:** `UNKNOWN`, `DEADLINE_EXCEEDED`,
`RESOURCE_EXHAUSTED`, `ABORTED`, `INTERNAL` and `UNAVAILABLE`. Every other status (`PERMISSION_DENIED`,
`NOT_FOUND`, `UNAUTHENTICATED` after its one renewal, …) reaches the caller at once rather than being retried
until the deadline, since no later attempt would answer differently.

**A missed keepalive is counted as silence.** [§6.6](../spec/06-deployment-runtime.md) gives
`housekeeping.invoke_keepalive_interval` a default of 30 s and makes three missed keepalives a broken stream.
A caller cannot read a node's configuration, so the sdk takes the default as the interval and treats a stream
that carries **no frame at all** for three of them as broken. Any frame restarts the count, not only a
keepalive: a gateway that sends progress or a result is alive, and counting only keepalives would break a
stream the node was using.

**A cancel is the unary rpc, not the in-stream frame.** [§17.1](../spec/17-cancellation-detach-attach.md)
offers both; `CallHandle::cancel` takes `Gateway.Cancel` so that cancelling works while the call's own stream
is broken or being re-attached, and needs no exclusive hold on the stream a caller is waiting on. The
in-stream `Detach` frame **is** used, because detaching is about this stream and nothing else.

**A caller's credentials are [§30.2](../spec/30-sdks-codegen.md)'s, and nothing more.** `federation` and
`client_secret` are supported; `private_key_jwt` is a method this release refuses **by name** rather than as
an unknown value, since it is in the table and arrives with the signing it needs. The method is `federation`
when nothing named one and an assertion is projected, and a named `federation` needs no projected file yet,
because the platform writes it before the first token is asked for. A federated assertion is read at **every**
fetch, not kept, for the same reason. A token response must carry a positive `expires_in`: without a lifetime
there is no two-thirds point to renew at, and a token the sdk cannot renew would expire mid-call. The lifetime
is measured on the runtime's monotonic clock, so a wall-clock jump cannot postpone a renewal, while a call's
deadline is read from a wall clock the composition of a client fixes, because the gateway sends it as one.

**An answer the sdk cannot read is never quoted.** The body of a token response holds an access token, so the
error of a malformed one names what was wrong and never the text. The same rule makes `ClientSecret`,
`UserToken` and `AccessToken` print themselves redacted.

**Metadata is checked for what every node refuses, and no more.** A name must be lowercase, carry only what a
header name may, and not be one Ostrel keeps for itself (`authorization`, `ostrel-*`, `grpc-*`,
`traceparent`, `tracestate`, `baggage`, [§23.3](../spec/23-edge-grpc.md) rule 5). Whether a name reaches a
responder depends on that node's `metadata.allowed_prefixes`, which only the node knows, so the sdk does not
guess at it: the admission refuses what it must.

**The four rpcs are function fields, not a trait.** `GatewayRpcs` holds one function per caller rpc, exactly
as the gRPC listener's `CallUseCases` do ([ADR 0078](0078-grpc-edge-for-callers.md)), so every rule above is
tested without a socket, and `transport` is the one place that speaks to the generated client over a channel
that connects lazily and reconnects by itself. The ports stay `Backend`, `Clock` and `KeyProvider`.

**The caller runtime lists `attach`, `moved` and `progress`** in `ostrel-capabilities`
([§30.9](../spec/30-sdks-codegen.md)), the three optional features it uses; the responder runtime adds its
own.

## Consequences

A caller of a call without an idempotency key learns `UNAVAILABLE / UNKNOWN` where a later release will
attach through a dedup record and answer the call's real outcome. That is the safe end of the trade and the
one [§30.4](../spec/30-sdks-codegen.md) names, and it is the reason `Call` has no key field to set: a caller
cannot ask for a resubmission the runtime would not make.

The keepalive interval is a constant of the crate, so an operator who lengthens
`housekeeping.invoke_keepalive_interval` beyond 90 s makes callers re-attach on a healthy stream. A
re-attach is cheap and transparent, but the two values have to move together; carrying the interval in
`Accepted` would let a node say it, and is the follow-up if an operator ever needs to.

Not resetting the backoff within one wait means a call that re-attaches many times ends up waiting up to 10 s
between attempts even after a stream that worked for a while. The alternative hammers a flapping node, and
the call's deadline bounds the total either way.

Cancelling through the unary rpc costs one rpc and one connection stream rather than a frame on a stream that
is already open, and a caller that cancels a call it is not attached to uses the same path.

Two `Result`s of tonic — building its endpoint from a validated `Endpoint` and installing a TLS config — are
handled and cannot be provoked, because this crate's own `Endpoint` already refuses everything tonic would.
They stay `Result`s rather than becoming an `expect`: the values come from a dependency, not from an
invariant this crate controls.

## Alternatives considered

**Resubmitting a call with an sdk-generated idempotency key**, as [§30.4](../spec/30-sdks-codegen.md) allows:
rejected for the core loop, because the node has no dedup record to attach the resubmission through, so the
key would buy nothing and the second submission would be a second call.

**Reporting a stream that broke before `Accepted` as `executed: NO`**: rejected. The header may have reached
the node, which may have admitted the call; `NO` would tell a caller it is safe to repeat an op that ran.

**A keepalive deadline a caller configures**: rejected, it is one more setting that has to agree with a node's
and that no caller can get right on its own.

**Cancelling with the in-stream `Cancel` frame**: rejected, it would make a cancel depend on the state of the
stream a caller is waiting on, and would need the stream's exclusive use while `result` holds it.

**A trait for the gateway's rpcs**: rejected, the ports are `Backend`, `Clock` and `KeyProvider` and a client
needs no fourth.

**Validating a metadata name against `metadata.allowed_prefixes`**: rejected, the prefixes are a node's
configuration and a caller that guessed them would refuse names the node allows.
