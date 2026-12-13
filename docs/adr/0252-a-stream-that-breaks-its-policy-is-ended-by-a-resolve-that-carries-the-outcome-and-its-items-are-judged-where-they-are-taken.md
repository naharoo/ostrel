# 0252. A stream that breaks its policy is ended by a resolve that carries the outcome, and its items are judged where they are taken

- Status: Accepted. Amends [0245](0245-a-streaming-call-is-admitted-with-its-channels-open-and-its-invocation-is-told-from-them.md) (decision 7)
- Date: 2026-12-12

## Context

[§16.6](../spec/16-streaming.md) has a stream end with `REJECTED` (caller items) or `RESPONDER_FAILED` (Responder items) when an item is over `max_item_bytes`, a direction carries more than `max_items`, or an item does not decode or validate. [ADR 0242](0242-the-backend-ends-a-stream-idle-or-interrupted-as-a-call-ending-with-a-reason-and-the-idle-end-is-stale-once-an-item-moved-its-entry.md) gave the Backend two ways to end a running streaming call, each with the outcome its reason fixes; `Fail` can end only an unclaimed attempt or a branch. The outcome of a violation is decided by the core and varies with the side and the rule, so neither fits. Only the first item is judged today (at admission); the others are bounded by their grant alone, so a Responder that relies on `validate_items` gets unvalidated items, and a Session parks frames without a bound in bytes.

## Decision

1. **`ResolveReason::StreamViolated { outcome }`** ends a streaming call as `StreamInterrupted` does ([ADR 0242](0242-the-backend-ends-a-stream-idle-or-interrupted-as-a-call-ending-with-a-reason-and-the-idle-end-is-stale-once-an-item-moved-its-entry.md) decisions 1 and 3): target a call, `Next::Final`, a call with no live attempt completes at once, a running one keeps the outcome pending while every live attempt stops, and a call that ended or is ending is `Stale`; a call that is not a streaming call is `Invalid`. The outcome is the core's: only `REJECTED` and `RESPONDER_FAILED` are taken (anything else is `Invalid`), with their `reject_reason`, `detail_code` and `detail` kept as given. The attempts are told to stop for the code's name (`REJECTED`, `RESPONDER_FAILED`), as `Fail` does. The `StreamIdle` entry goes with the end. Both adapters apply it and the conformance suite pins it (F342 to F344).
2. **The outcomes** are: a caller's item over `max_item_bytes`, `REJECTED` with `PAYLOAD_TOO_LARGE`; a caller's item past `max_items`, the same with detail code `MAX_ITEMS`; a caller's item that does not decode or validate, `REJECTED` with `INVALID_ARGUMENT`; a Responder's item over `max_item_bytes`, `RESPONDER_FAILED` with detail code `PAYLOAD_TOO_LARGE`, past `max_items` detail code `MAX_ITEMS`, invalid detail code `INVALID_RESPONSE`.
3. **Items are judged where they are taken, before they are appended**, in the order size, count, then decoding and validation (the cheapest first): the caller's `Invoke` conversation judges the items of its caller, the Session the items of its Responder. A violation appends nothing, ends that call by decision 1 and tells both sides by [ADR 0251](0251-a-stream-that-ends-is-ended-by-the-backend-and-both-sides-are-told-by-the-paths-a-stop-already-takes.md). `max_items` counts the first item, and 0 is no limit (as the wire says). The caller's conversation is told the limits and the schema when the call is admitted (`AdmittedCall.stream_policy`), the Session when the invocation is claimed (`InvocationStream` carries them); the first item's own check at admission is unchanged. `validate_items` false still decodes each item.
4. **The frames a Session parks are bounded in bytes**: at `PARKED_BYTES_PER_SESSION` (8 MiB) the Session reads no further frame until a step frees room, as it does at `STREAM_FRAMES_PARKED`. A frame larger than the room left is parked alone when nothing else waits, so no single frame can wedge the Session; with the item limit enforced a parked item is at most `max_item_bytes`. Chosen, not measured; M3g may tune it.

## Consequences

- Every end of a stream §16.7 and §16.6 name is now the end of a call, decided once by the Backend.
- A Responder may rely on `validate_items`: no item it is sent was left unchecked. `streams` is listed in `Welcome.capabilities`.
- A violation costs one decode per item where `validate_items` is true.

## Alternatives considered

- *Several reasons, one per violation.* Six variants in both adapters and the suite for what is one transition with a varying outcome; `Fail` already carries an outcome the same way.
- *Extend `Fail` to a running streaming call.* `Fail` is the pre-claim failure and its targets are attempts and branches nobody claimed; widening it weakens the checks that keep it from ending a running call.
