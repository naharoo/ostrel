# 0198. At the call deadline the pending end of another attempt that no responder produced becomes DEADLINE_EXCEEDED, and a produced result stays

- Status: Accepted. Amends [0126](0126-the-call-deadline-ends-the-yielding-of-a-timers-pending-outcome-and-a-cancel-after-it-replaces-nothing.md)
- Date: 2026-12-09

## Context

[ADR 0126](0126-the-call-deadline-ends-the-yielding-of-a-timers-pending-outcome-and-a-cancel-after-it-replaces-nothing.md) item 5 left a pending outcome that is the end of another attempt as it stood, whatever the call deadline did. The party of the call deadline is told `DEADLINE_EXCEEDED` at the deadline whatever is pending ([ADR 0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md) item 2), so a party of a later own deadline that read the call when the stopping attempt ended read that end where the party of the call deadline had been told `DEADLINE_EXCEEDED`.

A pending outcome is the end of another attempt when attempt n+1 ends for good while attempt n is still stopping, or a call that claimed nothing fails while an older attempt is stopping ([§11.10](../spec/11-call-lifecycle.md) step 4a). A winning `OK` and a non-retryable declared error are final at once and are never pending. What can be pending is: a handler that failed (`RESPONDER_FAILED`), a lost lease (`RESPONDER_LOST`), a queue that expired or a call with no usable group (`OVERLOADED`, `NO_RESPONDERS`), and a retryable declared error with no retry left (`APP_ERROR`).

## Decision

The rule to decide by: every party of one call is told the same terminal outcome, and a result a responder produced before the deadline is never thrown away for `DEADLINE_EXCEEDED`. Where the two halves conflict, the produced result stays.

1. **An end the Ostrel system decided becomes `DEADLINE_EXCEEDED`.** A pending outcome that is the end of another attempt and is a failed handler, a lost lease, `OVERLOADED` or `NO_RESPONDERS` is replaced at the call deadline instant by `DEADLINE_EXCEEDED` (executed `UNKNOWN`), exactly as a timer's is: when the reaper applies the deadline, when the stopping attempt ends at or after the deadline before the reaper ran, and when a cancel arrives at or after the deadline. The call then completes with it.
2. **A declared error stays.** A retryable `APP_ERROR` with no retry left is a result the handler produced. It stays the pending outcome, and the call completes with it, so a party of a later own deadline reads it where the party of the call deadline was told `DEADLINE_EXCEEDED`. This is the one case where two parties can be told different outcomes; it keeps the produced result, as the rule says.
3. **Before the deadline nothing changes.** The end of the stopping attempt one microsecond before the deadline completes the call with the end of the other attempt; a cancel before the deadline keeps it too ([ADR 0126](0126-the-call-deadline-ends-the-yielding-of-a-timers-pending-outcome-and-a-cancel-after-it-replaces-nothing.md) item 5 for a cancel). A cancel at or after the deadline is recorded and decides nothing but what the deadline decides.
4. **A winning result still wins.** An `OK` or non-retryable declared error the stopping attempt produces after the deadline completes the call whatever was pending or replaced.
5. **A Broadcast branch** with its own pending outcome follows the same rule in both Backends; the conformance cases cover a unicast call.

Both Backends mark the pending outcome of another attempt's end when they record it, and the deadline, the end of an attempt and a cancel read the mark (conformance F299 to F303).

## Consequences

A caller of a later own deadline is told the same `DEADLINE_EXCEEDED` as the party of the call deadline for a lost responder or a crashed handler, instead of the end of the second attempt. The reason of that end is no longer reachable from the outcome; the attempts and the stop reason are in the call record.

A Broadcast branch in this state has no conformance case: no helper builds a retrying branch, and the code is shared with the unicast call in the memory Backend and a separate loop in Redis (a row in the deferred list).

## Alternatives considered

- **Every pending outcome of another attempt stays.** Keeps the failure's detail but leaves three answers, the state ADR 0126 removed for timers. Rejected.
- **Every one becomes `DEADLINE_EXCEEDED`, a declared error too.** One answer for every party, but a result the handler produced would be thrown away. Rejected: the rule keeps a produced result.
