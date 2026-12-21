# 0468. The record says whether the end of an attempt led to a redelivery

- Status: Accepted. Amends [0445](0445-the-retry-scheduled-and-redelivered-events-wait-for-a-dated-record-of-them.md)
- Date: 2026-12-15

## Context

[0445](0445-the-retry-scheduled-and-redelivered-events-wait-for-a-dated-record-of-them.md) left the `redelivered` span event out because the record counts redeliveries but names no attempt that led to one.
A redelivery is a new attempt with its own span; the time of the event is the end of the attempt whose lease loss
or result caused it, which the record holds.

## Decision

- `AttemptRecord.redelivered` is true when the end of the attempt led to the redelivery of its invocation. The
  transition that redelivers sets it on the ended attempt in the same step; nothing else writes it. It is one
  flag, not a second timestamp: the attempt's `ended_at` dates the event.
- Memory sets it where `Next::Redeliver` is followed. Redis sets the field `redelivered` of the attempt's JSON
  (`att:{branch}:{n}`) in the script that redelivers, and the `call` reply ends each attempt row with `1` or `0`.
  An attempt written before the field is read as not redelivered. The layout version does not move (additive;
  nothing is released).
- An invocation that waited unclaimed is never redelivered (a queue expiry ends the call or retries), so only a
  claimed attempt carries the flag.

## Consequences

- The call span carries a `redelivered` event at the end of each attempt that led to one (core, same stage).
- Conformance F383 pins it for a result and a lost lease, in a unicast call and a Broadcast branch, and for the
  attempts that do not redeliver.
