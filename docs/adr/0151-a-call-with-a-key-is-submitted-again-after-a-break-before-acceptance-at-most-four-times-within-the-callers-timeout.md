# 0151. A call with a key is submitted again after a break before acceptance, at most four times, within the caller's timeout

- Status: Accepted. Amends [0080](0080-rust-sdk-caller-runtime.md)
- Date: 2026-12-07

## Context

[0080](0080-rust-sdk-caller-runtime.md) had the caller runtime submit a call once, because the node had no
deduplication. The node has it now, and the spec ([§17.4](../spec/17-cancellation-detach-attach.md),
[§30.4](../spec/30-sdks-codegen.md), [ADR 0134](0134-the-wire-changes-of-the-reliability-milestone-are-made-once.md))
says a call with an idempotency key is submitted again after a break before `Accepted` (a stream that
closed, or a `Moved`), and attaches through its dedup record, while a call without one never
is. The spec gives no bound, and the SDK cannot read a key that is a request field.

## Decision

- Naming a key never makes a call resubmittable: a node ignores a header key on an op with no key source, so
  a second submission would run the op twice. A `Call` is **keyed** only when it carries the contract's
  statement that the op deduplicates on its key: `Call::keyed_by_its_request` for an op whose key is a
  request field (the stub calls it after it checked the field), and, for an op whose key is in the header,
  `Call::deduplicating_on_its_key` (or `generating_a_missing_key`, which implies it), set by the stub and
  holding only together with a non-empty key. A hand-built `Call` that sets a marking asserts the contract
  itself. Only a keyed call is submitted again; a raw `Call::of`, with or without a named key, is not.
- **Only an `AT_LEAST_ONCE` op's call is marked.** The dedup record of an `AT_MOST_ONCE` op is deleted when its call ends
  `RESPONDER_LOST`, `RESPONDER_FAILED`, a retryable `APP_ERROR`, `UNAVAILABLE` or `INTERNAL`, "so a later request
  with the same key executes" (the idempotency section of the spec), possibly within a second of admission: a
  resubmission after that is a new execution the caller never asked for, and after `RESPONDER_LOST` the first may
  have run. Where a second execution is the contract (`AT_LEAST_ONCE`) it is harmless. So the stub marks a call
  only for an `AT_LEAST_ONCE` op with a key source, and an `AT_MOST_ONCE` op's call is never submitted again,
  whatever key it carries: the caller gets the interruption with `executed` unknown and may repeat the call with
  the same key knowingly. The spec's "only if the call has a key" stays a necessary condition; this adds one
  that weakens no guarantee.
- The window bounds the whole of a resubmission up to the write of its `CallHeader`, the token fetch and the
  connect included: a resubmission still opening its stream when the window closes is given up with the break
  the caller had. After the header is written the stream is followed as any other.
- A keyed call is submitted **four times at most** (the call and three resubmissions), each after the
  reconnect backoff the re-attach already uses, on the same `Connection`: a `Moved` before `Accepted` names
  no other node (it carries only a reason), so a resubmission goes to whichever node the client's one
  endpoint reaches, which behind a load balancer may be another node, and the node attaches it by the key.
- A resubmission is written only within `min(the caller's timeout, 60 s)` of the first submission, measured
  on the monotonic clock. Past it the caller gets the break that ended the last submission, `UNAVAILABLE`
  with `executed: UNKNOWN`, or `DeadlinePassed` when the caller's timeout is what ran out. The reason is that
  a late resubmission can start a new execution once the first released its dedup record. A call with no
  timeout is bounded by the 60 s alone. A silent stream before `Accepted` ends after three missed
  keepalives (90 s with the default interval), so it is never submitted again.
- When the caller gave a timeout, every resubmission carries what is left of it, in whole microseconds, and
  waiting for the rpc is bounded by it: past it the call ends with the interruption `DeadlinePassed`. A
  timeout too long to add to the clock is treated as none: nothing panics, the window bounds the call.
- Only a break the node may have admitted the call through is resubmitted: a closed stream, a
  `Moved`, and an rpc refused with `UNAVAILABLE`. A stream that ends with a status carrying the error of the
  connection under it (a transport reports a cut connection as `UNKNOWN` or `CANCELLED`, with its own error as
  the status's source) is a closed stream, not an answer of the gateway: an rpc that fails to open the stream that way is read as refused `UNAVAILABLE`, and is resubmitted like one. A node never writes `CANCELLED` itself, so a `CANCELLED` without a transport error was written by something between the caller and the node and reaches the caller. Every other status (including `CANCELLED`, `UNKNOWN`,
  `DEADLINE_EXCEEDED`, `RESOURCE_EXHAUSTED`, `ABORTED` and `INTERNAL`) and every answer of the node
  (including `IDEMPOTENCY_CONFLICT` and `RESULT_EXPIRED`) reaches the caller as it is.
- After the last submission the caller gets the last break, `UNAVAILABLE` with `executed: UNKNOWN`. A
  resubmission that was never written because the client could not fetch a token for it ends the call with the
  break of the submission before it, not with the `REJECTED/UNAUTHENTICATED` of the token: that submission may
  have been admitted, and a rejection would tell the caller nothing ran.
- A call without a key is never submitted twice: one `CallHeader` is ever written.

## Consequences

A resubmission with the same key cannot run the op twice, so no safety guarantee weakens. A node that keeps
breaking costs a caller four submissions rather than one. A caller that wants no resubmission makes a call the contract does not mark as keyed: naming a key does not mark it.
