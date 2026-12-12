# 0243. The claim of a streaming call arms its idle entry

- Status: Accepted; decision 3 amended: an item taken before the claim arms no entry (F345, M3e), so the claim has nothing to move for it
- Date: 2026-12-12

## Context

[§16.5](../spec/16-streaming.md) ends a stream `DEADLINE_EXCEEDED/IDLE_TIMEOUT` when no item is appended in either direction for `idle_timeout`, and M3's acceptance says a stream with no traffic ends at its idle timeout. [ADR 0240](0240-a-stream-channel-keeps-its-accounting-with-its-call-and-an-append-is-judged-in-one-order.md) moved the call's `StreamIdle` entry on every item taken and armed it nowhere else, so a stream that opened and never got an item had no idle bound but its `timeout`, which may be hours. The spec does not say when the idle time starts.

## Decision

1. **The claim arms the entry.** When a responder claims the invocation of a call whose policy has an idle timeout, the claim sets the call's one `StreamIdle` entry to Backend time plus that timeout, as it arms the attempt's `AttemptTimeout` and `Progress` entries from the attempt timer and progress interval of the same record. A call without an idle timeout (no stream, or 0) gets none, and a request-response call never has one.
2. **Why the claim and not the admission.** From the admission to the claim a call waits in a queue for a responder, bounded by its queue expiry and its deadline; the idle time is the time a stream has been given to run, which starts when a responder has it. An idle timeout shorter than the wait would end calls no responder had seen.
3. An item that is taken moves the entry as before; a claim after items were taken (the first item of `up` is appended with the call header before any claim) moves it to the claim's time plus the timeout, which is later, so the stream is never ended earlier than an item would have kept it. The entry goes with the call's other entries when it ends, and with a [ADR 0242](0242-the-backend-ends-a-stream-idle-or-interrupted-as-a-call-ending-with-a-reason-and-the-idle-end-is-stale-once-an-item-moved-its-entry.md) resolve.

## Consequences

- A claimed stream with no traffic comes due `idle_timeout` after the claim, and the reaper's `resolve(StreamIdle)` applies.
- A stream whose responder never claims it is ended by its queue expiry, its wait and its deadline, as any call is.

## Alternatives considered

- *Arm at admission.* Ends calls waiting for a responder; see decision 2.
- *Arm at the first grant.* The grant is the receiver's, and a stream whose receiver never grants would have no bound.
