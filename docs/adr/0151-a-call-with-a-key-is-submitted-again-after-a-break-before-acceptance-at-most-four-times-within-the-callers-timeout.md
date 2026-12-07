# 0151. A call with a key is submitted again after a break before acceptance, at most four times, within the caller's timeout

- Status: Accepted. Amends [0080](0080-rust-sdk-caller-runtime.md)
- Date: 2026-12-07

## Context

[0080](0080-rust-sdk-caller-runtime.md) had the caller runtime submit a call once, because the node had no
deduplication. The node has it now, and the spec ([§17.4](../spec/17-cancellation-detach-attach.md),
[§30.4](../spec/30-sdks-codegen.md), [ADR 0134](0134-the-wire-changes-of-the-reliability-milestone-are-made-once.md))
says a call with an idempotency key is submitted again after a break before `Accepted` (a stream that
closed or went silent, or a `Moved`), and attaches through its dedup record, while a call without one never
is. The spec gives no bound, and the SDK cannot read a key that is a request field.

## Decision

- A `Call` is **keyed** when the caller named a non-empty key, when the SDK generated one, or when the
  generated stub says the op reads its key from the request (`Call::keyed_by_its_request`, called by the stub
  of every op with a key field after it checked the field). Only a keyed call is submitted again; a raw
  `Call::of` is not keyed.
- A keyed call is submitted **four times at most** (the call and three resubmissions), each after the
  reconnect backoff the re-attach already uses, and each through the same connection logic, so it reaches the
  node `Moved` names or the next endpoint like a re-attach does.
- When the caller gave a timeout, every resubmission carries what is left of it, in whole microseconds, and
  waiting for the rpc is bounded by it: past it the call ends with the interruption `DeadlinePassed`.
- Only a break the node may have admitted the call through is resubmitted: a closed or silent stream, a
  `Moved`, and an rpc refused with a status a later attempt may pass. Every other refusal, and every answer
  of the node (including `IDEMPOTENCY_CONFLICT` and `RESULT_EXPIRED`), reaches the caller as it is.
- After the last submission the caller gets the last break, `UNAVAILABLE` with `executed: UNKNOWN`.
- A call without a key is never submitted twice: one `CallHeader` is ever written.

## Consequences

A resubmission with the same key cannot run the op twice, so no safety guarantee weakens. A node that keeps
breaking costs a caller four submissions rather than one. A caller that wants no resubmission names no key.
