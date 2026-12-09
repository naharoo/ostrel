# 0210. An attempt is stopped by the time its node says it has left, counted on the responder's monotonic clock

- Status: Accepted. Amends [0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md)
- Date: 2026-12-09

## Context

[ADR 0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md) gave an `Invocation` the deadline instants of its call and attempt, and the SDK stopped a handler when its own wall clock read that instant. A responder whose clock was ahead of the node's by an attempt's timeout stopped every handler at once, and one whose clock was behind stopped it late. The node has the Backend-time deadline and a clock it trusts; the responder has only a clock it cannot know to be right.

## Decision

`Invocation.time_left` (a `google.protobuf.Duration`) is what the attempt has left when the node hands the frame to the connection, after every wait for room in the stream: the earlier of the call's deadline and the attempt's own, less the node's Backend time, counted to the microsecond. An attempt whose instant has come or passed is sent a time of zero, never a negative one: the field is set, so zero tells "no time" apart from "not told". The node computes it for each invocation as its frame is written, so a redelivered attempt and a retry each carry their own. Where the node cannot read Backend time the field is left unset.

There is no capability: the node sends the field in every `Invocation` and the SDK always reads it.

A responder stops the handler when that time has passed on its monotonic clock, counted from the moment it reads the frame, so the time the frame spends on the way, which the node cannot see, makes the stop later than the node's own deadline, never earlier (the error is one-sided); the node's deadline still ends the call. Zero stops the handler before it runs. A handler that returns at the very instant its time runs out has returned: where its result and the end of the time are both ready in one poll, the result is taken and the handler is not told it was stopped, because the stop would only change what a handler that already has its answer reads. The wait is a biased select, handler first, for that reason. The responder's wall clock is read for no stop at all. An `Invocation` without the field has no stop of the responder's own: the node's stop notice ends the handler. A negative time is a frame the SDK cannot read: the invocation is unreadable but answerable, as one whose deadline is no point in time.

`deadline` and `attempt_deadline` stay in the frame for display, `Ctx::deadline` and `Ctx::attempt_deadline`.

## Consequences

A responder's clock error no longer moves a stop, which closes the row *A deadline stop that trusts the responder's clock*. The stop follows real time on the responder, so a scenario can no longer move it by moving the node's manual clock: the node's own deadline, which it does move, ends the call and asks the responder to stop.
