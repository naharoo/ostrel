# 0122. A party is answered the pending outcome of a stopping call once, and a winning result of the stopping attempt is the outcome of the call

- Status: Accepted. Amends [0099](0099-what-the-first-milestones-calls-scenarios-pin-where-the-spec-says-two-things.md). Amended by [0126](0126-the-call-deadline-ends-the-yielding-of-a-timers-pending-outcome-and-a-cancel-after-it-replaces-nothing.md)
- Date: 2026-12-06

## Context

A cancel or the call deadline of a running unicast call decides an outcome and stops the attempt: the call stays `RUNNING` with a pending outcome (`CANCELLED` or `DEADLINE_EXCEEDED`, executed `UNKNOWN`) until its last live attempt ends ([§11.10](../spec/11-call-lifecycle.md), [§17.3](../spec/17-cancellation-detach-attach.md)). The spec says two things about what the parties are told meanwhile:

- [§17.3](../spec/17-cancellation-detach-attach.md) "all attachments are immediately answered `CANCELLED`", [§11.9](../spec/11-call-lifecycle.md) the attachments of the call deadline "get `DEADLINE_EXCEEDED` immediately", and [§11.10](../spec/11-call-lifecycle.md) step 4b that "attachments, `GetCall`, cancel responses and dedup duplicates all consistently see `CANCELLED`".
- [§13.5](../spec/13-retries-redelivery.md), [§11.10](../spec/11-call-lifecycle.md) step 5, [§14.6](../spec/14-idempotency-dedup.md) and [§17.3](../spec/17-cancellation-detach-attach.md) item 3 "a late `OK`/declared error is recorded as the final outcome and cached for dedup".

A party answered `CANCELLED` and a later reader of an `OK` the handler produced are both right about what they saw; no sentence says which of them the call's outcome follows. [ADR 0099](0099-what-the-first-milestones-calls-scenarios-pin-where-the-spec-says-two-things.md) settled it for a result after the deadline and left the cancel and the `stop_grace` cases to this release.

## Decision

For a running unicast call whose attempt is stopping, by a cancel or by the call deadline:

1. **What is decided.** The Backend records the pending outcome in the transition, once: the first stop reason wins, and a later one only reaches the attempt ([§11.10](../spec/11-call-lifecycle.md) step 4b). `GetCall` and a read of the call show it as the pending outcome of a call that is still in progress.
2. **What a party is told, and when.** One rule for every party and every pending outcome, read when the party reads the call (at once when its node hears the call changed, at the next poll at the latest). The outcome of a cancel, and whatever outcome is pending once a cancel stands, answers every party at once: a cancel is answered even where the call already holds the end of another attempt as its pending outcome, which the first-wins rule keeps. The outcome of the call deadline answers at once the parties whose own deadline is not after the call's. Any other pending outcome, a timer's or the end of another attempt, may still be outrun by the stopping attempt's own result, so its parties wait until the call deadline, when the parties whose own deadline is not after the call's are answered `DEADLINE_EXCEEDED` (executed `UNKNOWN`) and not the pending outcome, so that the party of the call deadline is told the same whatever stopped the attempt first. A party whose own deadline is after the call's, a duplicate or a re-attach that joined late, is not answered by the call deadline: it waits for the call's final outcome within its own time, and gives up `DEADLINE_EXCEEDED` (executed `UNKNOWN`) at its own deadline if the call has not ended. A party that reads the call before the stop began waits on. An answer is final for the party that got it; no later read changes it.
3. **What a winning result changes.** A winning `OK` or non-retryable declared error of the stopping attempt, reported before the attempt ended any other way, is the outcome of the call: it is stored with its result, cached for dedup, and read by `GetCall`, by an attach and by a duplicate from then on. It does not reach a party already answered. Every answer given before it said `executed: UNKNOWN`, which stays true.
4. **What `stop_grace` changes.** With `stop_grace` set, an attempt still stopping when the grace ends is treated as gone: the pending outcome becomes final, the dedup record is released, and a result the attempt reports afterwards is refused `Gone` and recorded nowhere. This is the trade the operator opts into ([§11.11](../spec/11-call-lifecycle.md)). With it unset nothing but the attempt's own end (a result, an acknowledged cancel, a lost lease) ends the stop, so the dedup record stays `IN_FLIGHT` and a duplicate attaches.
5. **A Broadcast** is unchanged: its decided outcome is the answer ([§15.4](../spec/15-broadcast.md)).
6. **How the stop reaches the responder.** A node that hears a stop notice for an attempt its Session holds reads the call, which renews no lease, and sends the responder `CancelInvocation{ref, reason}` with the reason the Backend recorded. The Session holds every attempt it claimed and every attempt the Backend re-homed to it by a resume or a heartbeat, so the frame reaches a responder that reconnected. An attempt the notice finds ended is told `GONE` in a `HeartbeatAck`. No capability gates the frame (the capability names of [§30.9](../spec/30-sdks-codegen.md) have none for it, and the responder's SDK has always read it); a notice lost in a gap changes only latency, because the next heartbeat answer says `CANCEL_REQUESTED`.

The sentence that yields is §11.10 step 4b's "consistently see `CANCELLED`" (and §17.3's "immediately" read as "until the call completes"): after a winning `OK` every reader sees the `OK`. No sentence about recording a late result yields, so no result a handler produced inside the grace is lost, and no party is told `executed: NO` of a call that may have run. This is a reading of two requirements that carry no `[SD]` mark, so the maintainer must confirm it; the spec now says it, marked `[SD]`.

A node of this release already behaved this way; what this decision adds is the promptness, with the listener of the Backend's event stream, and the end-to-end scenarios that pin each cell.

## Consequences

[ADR 0099](0099-what-the-first-milestones-calls-scenarios-pin-where-the-spec-says-two-things.md) is amended: its cancel paragraph is this decision.

Two readers of one call can hold different outcomes, `CANCELLED` from the stop and `OK` after it. A caller that needs the handler's result after a cancel reads the call by its id, as it does after a deadline.

## Alternatives considered

- **The pending outcome is final and a late `OK` is dropped.** Every reader would agree, but a result the handler produced would be lost to a caller that re-attached after its own cancel, and the first-wins table of [§13.5](../spec/13-retries-redelivery.md) would not hold. Rejected.
- **A party is told only the outcome the call ends with.** It would wait for the handler, which is what a cancel and a deadline are there to avoid. Rejected.
