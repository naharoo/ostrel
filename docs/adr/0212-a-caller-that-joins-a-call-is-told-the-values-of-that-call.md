# 0212. A caller that joins a call is told the values of that call

- Status: Accepted. Amends [0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md)
- Date: 2026-12-09

## Context

A duplicate admitted by its idempotency key becomes an attachment of the call that holds the key. Until now its `Accepted` carried the revision of the op as it is now and the policy resolved again for this request, and a `deadline` that no joined call limited. After a push that changed the op, the caller was told a revision and a policy the call it waits on was never admitted under. The spec defines `Accepted.deadline` as the attachment's deadline and says nothing of the other fields for a joined caller.

## Decision

The maintainer decided that a caller that joined a call is told the call's own values. Admission of a duplicate reads the record of the call it joined and takes from it:

- `revision`, `effective_timeout`, `effective_wait_for_responder` and `effective_max_attempts` (and the attempt timeout the core holds), as stored in the call's policy snapshot, which is the policy after the first caller's tightening.
- `deprecated` from the revision the call names, read through the node's revisions (the latest or the stored older one). A revision the node cannot read, because the Backend no longer has it or because the read failed, is reported not deprecated and the duplicate still joins: the flag is a warning, and its absence weakens no delivery, safety or security guarantee.
- `deadline`: the caller's admission time plus its own tightened timeout, never later than the call's deadline.

A call that has ended and whose result is replayed is told the same values; the deadline cap then stands at a deadline that may be past, which answers nothing early, because a finished call answers a waiting party before its deadline is read.

Where the record cannot be read the admission ends `INTERNAL` with `executed: UNKNOWN`: `BACKEND_AMBIGUOUS` for a failed read, and the contradiction outcome for a record or policy the Backend says exists and does not hold. The refusal is counted under `INTERNAL` in `ostrel_calls_total`, once, because the duplicate has no call of its own to count it when it ends. The Backend keeps its answer for the key until the caller's deadline, so the same request sent again is attached again. A call record swept between the Backend's answer and this read is a record the Backend says exists and does not hold: it ends the same way as a result the Backend does not confirm. The current policy is never sent in place of the call's.

The duplicate's own timeout is still tightened by the current policy: it is the caller's wish, and the call's deadline caps it.

## Consequences

The admission of a duplicate costs one read of the call record, which the caller's first poll repeats. A duplicate no longer succeeds when the Backend cannot read the call; it is refused and may be repeated. No proto change.

## Alternatives considered

- Keep the current policy and revision: rejected by the maintainer, it tells the caller what the call is not.
- Join whatever the Backend can read, with the current values as a fallback: it would send the current policy for a call this node could not read, which the decision forbids.
