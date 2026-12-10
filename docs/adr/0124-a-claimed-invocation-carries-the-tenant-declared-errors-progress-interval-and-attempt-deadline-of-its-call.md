# 0124. A claimed invocation carries the tenant, declared errors, progress interval and attempt deadline of its call

- Status: Accepted. Amends [0079](0079-grpc-edge-for-responders.md). Amended by [0138](0138-an-invocation-carries-the-types-of-the-revision-its-call-was-admitted-under-and-none-where-the-node-cannot-read-them.md) and [0210](0210-an-attempt-is-stopped-by-the-time-its-node-says-it-has-left-counted-on-the-responders-monotonic-clock.md)
- Date: 2026-12-06

## Context

[ADR 0079](0079-grpc-edge-for-responders.md) left `tenant`, `declared_errors`, `progress_interval` and `attempt_deadline` of the proto's `Invocation` unset because the port's `Invocation` did not carry them. A responder needs them: the interval and the deadline tell an SDK how it must behave ([§18.7](../spec/18-responders.md)), the declared errors which errors it may return. Every one is already stored: the call's record holds the tenant and the policy snapshot with the declared `errors`, the `progress_interval_ms` and the `attempt_timeout_ms`, so no stored layout changes.

## Decision

The port's `Invocation` gains `tenant`, `declared_errors` (in the policy's order), `progress_interval` and `attempt_deadline`, and both Backends fill them from the record when a claim builds the invocation.

`attempt_deadline` is the attempt's own claim plus the attempt timeout, so a redelivered attempt counts from its claim, and it is absent without an attempt timeout, as the proto says. The Redis claim script does not return the claim's time, so the adapter reads it as the lease end minus the lease ttl, which the script grants as exactly one ttl.

The edge puts the four in the frame. `request_type` and `response_type` are not in the record, `initial_credits` and `stream` belong to streams, so the edge leaves those four unset.

`LAYOUT_VERSION` stays 1: nothing stored changes, and a call admitted before reads as it meant, because a policy without the fields is a call without them.

## Consequences

A handler learns its constraints from the invocation. Nothing in a Backend's stored data or scripts changes. A later script that returns the claim's time would let the Redis adapter stop deriving it.
