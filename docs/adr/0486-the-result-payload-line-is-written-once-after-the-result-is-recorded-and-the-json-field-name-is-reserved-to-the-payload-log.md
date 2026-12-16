# 0486. The result payload line is written once, after the result is recorded, and the json field name is reserved to the payload log

- Status: Accepted. Amends [0475](0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md)
- Date: 2026-12-15

## Context

[0475](0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md) said the
response is logged "once per attempt" but wrote it before the Backend recorded it, so a result the Backend refused
was written, and a Responder that sent its result again wrote it again. Its decision to name the field `json`, so that
the writer's never-logged-word rule (a name ending in `payload`) does not redact it, left nothing that marks `json` as
the one carrier of a payload: a later line logging a user-supplied value as `json` would pass silently.

## Decision

- The result's payload line is written after the Backend recorded the result, and only for the first recording of it:
  a result the Backend refused (a failure of the Backend, `Gone`, `AlreadyCompleted`) and an exact replay the Backend
  accepted again (`Made::Replay`) write nothing. A result that breaks the contract is recorded as the failure it
  makes of the attempt, so its payload is still written, as the Responder sent it.
- The field name `json` belongs to the payload log: a tracing field name is a literal and cannot be a constant, so a
  test of the `ostrel` crate scans every crate's non-test sources for a log or span call that names a field `json`
  and fails for any file but the payload log.

## Consequences

- A result's payload costs one clone of the reported payload for an op that opts in, held until the Backend answers.
- A Backend failure that the Responder retries writes the line once, when a retry is recorded.
