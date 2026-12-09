# 0126. The call deadline ends the yielding of a timer's pending outcome, and a cancel at or after it replaces nothing

- Status: Accepted. Amends [0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md). Amended by [0198](0198-at-the-call-deadline-the-pending-end-of-another-attempt-that-no-responder-produced-becomes-deadline-exceeded-and-a-produced-result-stays.md)
- Date: 2026-12-06

## Context

An attempt timeout or a missed progress report stops the attempt of a running call and leaves a pending outcome (`DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT` or `RESPONDER_FAILED/PROGRESS_TIMEOUT`) that yields to an explicit cancel, because nobody has been told it ([§11.10](../spec/11-call-lifecycle.md) step 4b). [ADR 0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md) answers the parties whose own deadline is not after the call's `DEADLINE_EXCEEDED` at the call deadline, whatever stopped the attempt first. So at the call deadline the pending outcome of a timer has been delivered, as `DEADLINE_EXCEEDED`, while the Backend still held the timer's outcome and still let a later cancel swap it for `CANCELLED`. The parties then held three answers: the party of the call deadline `DEADLINE_EXCEEDED`, a party of a later own deadline `CANCELLED`, and `GetCall` `CANCELLED`.

## Decision

For a running unicast call, and for each branch of a Broadcast with its own pending outcome and the Broadcast's deadline, whose pending outcome is a timer's (the one that yields to a cancel):

1. **The call deadline ends the yielding.** When the call deadline is applied, the pending outcome becomes `DEADLINE_EXCEEDED` (executed `UNKNOWN`), the outcome the party of the call deadline is told. Nothing replaces it afterwards.
2. **A cancel before the deadline replaces the timer's outcome**, as before: `CANCELLED` is the pending outcome from then on.
3. **A cancel at the call deadline instant or after it replaces nothing in the sense of `CANCELLED`.** The cancel is recorded and reaches the attempt as a stop with its reason, and the pending outcome becomes `DEADLINE_EXCEEDED`, exactly what applying the deadline gives, whether or not the deadline reaper has run yet. Every party, a party of a later own deadline and `GetCall` included, reads the one answer the party of the call deadline was told. The instant is read as Backend time in the transition.
4. **The end of the stopping attempt at or after the deadline applies the same rule.** When an attempt a timer stopped ends at the call deadline instant or after it, by the cancel the responder acknowledged, by the stop grace or by a lost lease, before the deadline reaper ran, the pending outcome becomes `DEADLINE_EXCEEDED` before the call completes with it, so the call ends with the answer the party of the call deadline was told. A winning `OK` or declared error of the attempt still wins ([ADR 0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md) item 3): it is read before the pending outcome.
5. **Other pending outcomes are unchanged.** A pending outcome that does not yield (a cancel's, the end of another attempt) stays whatever stands first. A cancel at or after the deadline of a call with no pending outcome yet is the first stop and decides `CANCELLED`.

Both Backends do this inside the `cancel`, the deadline and the attempt-end transitions (conformance F218, F219, F225, F226, F227 for a unicast call, F228, F229, F230 for a branch).

## Consequences

The conformance cell of the first-wins rule no longer applies the deadline between the timer and the cancel: the deadline is now what ends the yielding. A caller that cancels after its call deadline is told `DEADLINE_EXCEEDED`, as every other party is, and not `CANCELLED`.

The pending outcome that is the end of another attempt is not replaced by the deadline, so a party of a later deadline that a cancel answers reads that outcome where the party of the call deadline was told `DEADLINE_EXCEEDED`. That cell is left as it was.

## Alternatives considered

- **The deadline leaves the timer's outcome and only a cancel after it keeps it.** The pending outcome would be `PROGRESS_TIMEOUT` where the party of the call deadline was told `DEADLINE_EXCEEDED`. Rejected: one answer needs one outcome.
