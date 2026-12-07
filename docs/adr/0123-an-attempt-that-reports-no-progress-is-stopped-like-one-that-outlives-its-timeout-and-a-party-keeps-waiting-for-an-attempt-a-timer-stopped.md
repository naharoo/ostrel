# 0123. An attempt that reports no progress is stopped like one that outlives its timeout, and a party keeps waiting for an attempt a timer stopped

- Status: Accepted. Amends [0079](0079-grpc-edge-for-responders.md)
- Date: 2026-12-06

## Context

[ADR 0079](0079-grpc-edge-for-responders.md) refused an op with a `progress_interval` by name because no node reaped the `Progress` expiry the Backend creates at a claim. The Backends keep that expiry and stop an attempt on it (`resolve` with `ProgressMissed`, conformance F105 and F123); what was missing is the node's reaper and the core's decision. [§18.7](../spec/18-responders.md) and [§11.10](../spec/11-call-lifecycle.md) say what that decision is.

[§11.10](../spec/11-call-lifecycle.md) step 7 says the attachments of a call keep waiting for the final outcome when an attempt or progress timeout, not a cancel or the call deadline, stopped the attempt. [ADR 0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md) settled what a party is told when a cancel or the deadline stops a call. A node answered a party the pending outcome of any stopping call, so a caller of a call whose attempt timer stopped was told `RESPONDER_FAILED/PROGRESS_TIMEOUT` (or `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT`) while the handler's `OK` went on to win the call.

## Decision

1. **The Progress reaper.** Every node reaps `Progress` entries. An attempt whose entry is due is stopped with the outcome `RESPONDER_FAILED`, detail code `PROGRESS_TIMEOUT`, executed `UNKNOWN`, through the one continuation rule every end of an attempt asks. `RESPONDER_FAILED` in `retry_on` covers it, and an at-least-once call with a retry left gets `StopAndRetryAt`; anything else gets `Stop` with the failure pending. The stopping attempt may still win with a late `OK` or a non-retryable declared error. The Backend answers the stop as stale when the attempt reported progress since the entry was claimed; a heartbeat is not progress.
2. **A party waits for every pending outcome of a unicast call but a cancel's and the call deadline's.** A party that reads a unicast call whose pending outcome is neither `CANCELLED` nor the call deadline's `DEADLINE_EXCEEDED` (a timer's `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT` and `RESPONDER_FAILED/PROGRESS_TIMEOUT`, and the final outcome of any other attempt that arose while an attempt still stops: `NO_RESPONDERS`, `OVERLOADED`, `RESPONDER_FAILED`, `RESPONDER_LOST`) keeps waiting, because the handler's answer, if it comes, is the outcome of the call. At the call's deadline it takes the pending outcome. A cancel that replaces the pending timer outcome is answered at once, as before.
3. **The refusal is lifted.** `supported_semantics` no longer refuses an op that asks for progress. It refuses exchange patterns other than request-response and payload encryption, which belong to later milestones.

4. **An acknowledgement cannot remove an entry that was re-armed after its claim.** The expiry ids are fixed per subject, so a progress report moves the `Progress` entry of its attempt and a later backoff creates the `RetryDue` entry of its branch again, while a handler that read the subject before is still holding the old claim. `ack_expired` removes an entry only while the claim that hid it still holds it: the memory Backend flags the entry as claimed until anything schedules it again, and the Redis adapter records the hold of each claim beside the entry and removes the entry only while its time is that hold. The handlers need no rule of their own for this; the one that has (`AttemptLease`, which also leaves a renewed lease) keeps it.
5. **A reaper pass is bounded by its claim hold.** A pass starts handling an entry only within half of `CLAIM_TTL` after its claim, by the node's monotonic clock; the rest stay hidden until the hold lapses and then come due for any node's next pass. The pass reports them as `deferred`.

## Consequences

[ADR 0079](0079-grpc-edge-for-responders.md)'s refusal of a progress requirement is replaced by this decision.

The interval reaches the responder in its `Invocation` ([ADR 0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md)), and a progress report in a `Heartbeat` entry (percent 0 to 100, a message of at most 256 characters; an invalid one refuses the frame) reaches the Backend with the attempt it names and alone re-arms the `Progress` expiry. The node lists the `progress` capability, so the SDK sends `ctx.progress` in a heartbeat entry and an op that asks for progress is satisfied by a handler that reports within the interval; one that reports none ends `RESPONDER_FAILED/PROGRESS_TIMEOUT`. No `Progress` frame reaches a caller yet.
