# 1521. A claim that finds a group lock taken asks again on the clock port, and a Backend of one shard does not

- Status: Accepted
- Date: 2026-12-28

## Context

A claim under a group limit takes the lock of the group on its shard, counts the places, and releases it. A second claim that finds the lock taken, held by a claim that is still deciding, used to report no room, which left a call waiting that room was about to be made for.

## Decision

The router asks again, at most `LockRetry::ASKS` (400) times, `LockRetry::PAUSE` (5 ms) apart, the pause waited on the `Clock` port (`wait_on`) and never on a timer of the router's own. The default is to ask once. The composition root gives a Redis of several endpoints `LockRetry::on` the system clock; a Redis of one endpoint is not a `ShardedBackend` and wires none. The Redis conformance factory gives it a clock whose waits return at once.

The bound is two seconds, below the 30 s lease of the lock, so a claim that finds the lock taken for the whole bound answers no room as a full group does and never outlives a lock that lapsed.

## Consequences

A claim contending for a group is delayed by up to two seconds under contention rather than refused. The seam adds a clock to the router; the architecture rule that time enters only through injected seams holds.
