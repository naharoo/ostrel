# 0130. The retries a Broadcast spent finding a group count against every one of its branches

- Status: Accepted
- Date: 2026-12-06

## Context

A Broadcast that finds no group, or whose dispatch the Backend refuses as stale, ends an attempt of the call before it has any branch, and the retry rule backs it off as one call ([ADR 0120](0120-a-broadcast-goes-to-every-group-with-a-live-registration-is-read-as-finished-once-decided-and-is-served.md)). Its branches then start at the attempt that retry makes. [§15.3](../spec/15-broadcast.md) says each branch behaves like a unicast call: its own attempts, leases and retries, bounded by the policy's `max_attempts`. The spec does not say whether the attempts spent before the branches existed belong to the branches' count, and the maintainer approved the reading that they do.

## Decision

The attempts a Broadcast spent finding a group count against every branch: a branch starts at the attempt number the call had reached when the branches were dispatched, so a branch never exceeds `max_attempts` attempts in all, counted from the first attempt of the call. A branch's own retries after that are decided by the one retry rule from that number on. Conformance F205 pins it on both Backends: the retry's dispatch makes attempt 2 of every branch.

## Consequences

- A Broadcast whose policy allows `n` attempts and that spent `k` of them finding a group gives each branch `n - k` attempts at most; with `k = n - 1` every branch has one.
- Retries are restricted, never extended, so no delivery guarantee is weakened.
- [§15.3](../spec/15-broadcast.md) carries the rule as plain text, as the maintainer approved it.

## Alternatives considered

- Counting each branch from its own first attempt: a branch could then run up to `max_attempts` attempts after the call spent some finding a group, and the call as a whole would exceed what the policy allows.
