# 1504. The times of a call are stamped by the shard that stores it, from a duration

- Status: Accepted
- Date: 2026-12-27

## Context

A Backend of several shards has several clocks. A transition that compared a time read from one shard with one stored on another would compare two clocks. The node used to compute the deadline of a call from `now()` and send it in `NewCall`.

## Decision

An absolute time that is stored on a shard is stamped inside that shard from a duration, or derived from a time that same shard returned; no transition compares times read from two shards. `NewCall` carries `timeout: Duration` in place of `deadline: Ts`. `Admission::Admitted` carries `admitted_at` and `deadline`, stamped by the Backend from its own clock in the step of the admission; a replay answers those of the first admission. A timeout that is zero or whose deadline lies beyond the time range is Invalid and writes nothing. The core takes the times of a call from this answer and no longer from a read of `now()` before it. The conformance suite gains F494.

## Consequences

Every adapter and the conformance suite change with the port. The core reads the deadline of a call from the answer of its admission. Backends of one shard behave as before, since the one clock stamps everything.

## Alternatives considered

Keeping `deadline: Ts` in `NewCall` and having the node read `now()` of the shard it sends to was rejected: the read and the admission are two steps, and a clock that moved between them, or a second shard, makes the deadline wrong.
