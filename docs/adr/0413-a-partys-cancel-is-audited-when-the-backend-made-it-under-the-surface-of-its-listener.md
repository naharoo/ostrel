# 0413. A party's cancel is audited when the Backend made it, under the surface of its listener

- Status: Accepted
- Date: 2026-12-15

## Context

The audit log records `call.cancelled` on any surface, with actor and reason. Only an operator's cancel through the
Admin API wrote it; the cancellation use case of the core had no audit seam, so a party's cancel through gRPC or
HTTP left no record. Three cancels of a party reach the use case: one sent on the call's own stream, one by call id
and one by idempotency key. A fourth, the cancel the node makes because the caller of a streaming call left, is
not the party's act.

## Decision

`Cancellations` is given the audit log with `audited_by` when the node builds it. A cancel of a party whose answer
says the Backend made it (`Made::New`, on a stopping or a finished call) records `call.cancelled`, `accepted`,
with the Client id as `client_id`, the call id as the target, the `reason`, and as the surface the kind of the
listener the party came through (`grpc` or `http`). A cancel sent on a call's stream carries that kind in the
conversation's seams, which each edge fills.

The record joins the audit queue, which never waits for the Backend, and the log's own failures are reported on
the log; the cancel is answered whatever happens to its record.

A cancel that made nothing records nothing: a party repeating a cancel, or cancelling a call that already
finished, is not an event, and the first cancel's record says what happened. A cancel that found no call, that the
op's rule refused (answered as an unknown call) or that the Backend failed to take records nothing here either:
the refusal would confirm nothing to the party and the failure is the Backend's own.

The cancel the node makes because the caller of a streaming call left (`cancel_unruled`) is not recorded: it is
the node acting on a disconnect, not a decision of the party.

## Consequences

- The audit log shows the cancels of parties beside those of operators, told apart by `surface` (`grpc` or `http`
  against `admin_api`) and `client_id`.
- A cancel refused by the cancel rule leaves no record. A denied-cancel record would let a party fill the log by
  guessing call ids, which the unverified-peer rule exists to prevent for requests nobody verified.
- The DEFERRED row on a party's cancel not being audited is closed.

## Alternatives considered

- Recording every cancel, including repeats: a repeat is not a change, and the operator's replay carries
  `effect=none` only because an operator's write is always an act of its own.
- Recording at the edges: it would put a rule in two adapters and miss the by-key path.
