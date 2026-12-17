# 0634. A streaming op ignores the retry attempts its cluster or service set

- Status: Accepted
- Date: 2026-12-17

## Context

`RETRY_STREAMS` invalidates a streaming op whose `max_attempts` is not 1, so a cluster whose default was higher invalidated every streaming op that did not pin 1 (decision 34 of M7).

## Decision

A streaming op's effective `retry.max_attempts` is 1 unless its own `(ostrel.op)` sets it, whatever the cluster or the service says; the rule still refuses an op that sets more. The change is in the reading of a contract's ops, so every consumer sees it.

## Consequences

The `Feed` ops of the example contract no longer need their pin.
