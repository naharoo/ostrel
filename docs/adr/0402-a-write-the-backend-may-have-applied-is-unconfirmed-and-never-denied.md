# 0402. A write the Backend may have applied is unconfirmed and never denied

- Status: Accepted. Amends [0389](0389-an-operators-cancel-is-a-use-case-of-its-own-that-no-call-rule-judges.md), [0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md), [0391](0391-a-forced-removal-is-found-in-the-live-listing-answers-what-it-removed-and-bars-nothing.md), [0392](0392-deleting-a-contract-is-refused-while-an-op-of-it-is-in-use-and-names-the-ops.md). Amended by [0426](0426-a-backend-failure-of-its-own-on-a-write-is-unconfirmed.md)
- Date: 2026-12-15

## Context

`BackendError::Ambiguous` says the Backend may have executed the write it was asked for. The control port
collapsed it with `NotExecuted` into "the Backend did not answer" and recorded every failed write as `denied`, so
the audit log could say that an operator's cancel, removal or deletion was denied when it had happened. A bulk
that counted an ambiguous cancel as not made could also be one short. [ADR 0389](0389-an-operators-cancel-is-a-use-case-of-its-own-that-no-call-rule-judges.md) promised "the audit record says the cancel was not confirmed"; the code did not do it.

## Decision

- `WriteError::Unconfirmed` carries the Backend's `Ambiguous`; `NotExecuted` stays `Unavailable`.
- The answer is a 503 whose problem type is `urn:ostrel:control:unconfirmed` and whose detail says the write may
  have been applied and should be checked before it is repeated.
- The audit outcome `unconfirmed` is added beside `accepted` and `denied`. Every write route records an
  unconfirmed write with it: the single cancel, the removal, the deletion and the bulk.
- A bulk whose cancel is unconfirmed ends as partial with the count of the cancels that were confirmed, even when
  that is zero, and its record has outcome `unconfirmed` and the unconfirmed failure as its `partial` detail.

## Consequences

- The audit log never states that a write was denied when it may have been made.
- A reader of `GET /audit` meets a third outcome.
- ADR 0389's claim is now true.
