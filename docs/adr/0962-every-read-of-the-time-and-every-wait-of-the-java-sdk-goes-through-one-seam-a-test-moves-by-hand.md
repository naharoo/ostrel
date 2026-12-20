# 0962. Every read of the time and every wait of the Java SDK goes through one seam a test moves by hand

- Status: Accepted
- Date: 2026-12-19

## Context

A test that waits for a real timeout is slow and flaky. The Rust SDK reads time and waits only through `Time`, with named waits and a manual clock ([0228](0228-the-sdks-timers-read-one-injected-time-seam-and-an-end-to-end-party-opts-into-the-manual-clock.md) where present).

## Decision

The Java SDK owns `Time` (a monotonic `Moment` since the client started, the wall clock, `sleep`, `sleepUntil` and `within`, which bounds a future by a wait) over a `Time.Source`. Every wait has a name (`Wait`), such as `sdk-token-request`, `sdk-keepalive-silence` or `sdk-resubmission-backoff`. The runtime source schedules on one daemon timer thread; the test source, `ManualTime`, completes waits only when a test advances it and counts waits started, asleep and ended, so a test orders on those conditions. Renewal of an access token is measured on the monotonic clock, so a wall clock that steps cannot move it. The full-jitter `Backoff` (window 100 ms doubling to 10 s) takes an injectable draw.

## Consequences

No production code calls `System.nanoTime`, `Instant.now` or `Thread.sleep` outside the runtime source, and no test sleeps.
