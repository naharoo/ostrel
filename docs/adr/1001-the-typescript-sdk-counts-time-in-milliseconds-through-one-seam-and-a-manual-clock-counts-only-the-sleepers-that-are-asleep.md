# 1001. The TypeScript SDK counts time in milliseconds through one seam, and a manual clock counts only the sleepers that are asleep

- Status: Accepted. Amended by [1028](1028-the-corrections-of-adrs-1001-1019-1042-and-1044-are-recorded-here-and-not-in-place.md): the runtime reads wall time on every reading
- Date: 2026-12-19

## Context

Every timer of the SDK (the resubmission window and backoff, the attempt bound, the keepalive silence, the detach grace, the token request, the connect bound) decides whether a call is delivered, resubmitted or given up. A test that waits on the wall clock for any of them is a test that can fail intermittently, and the determinism rules forbid it. ADR 0921 has every port fill the time seam with a manual clock the driver advances.

## Decision

The runtime reads time only through `Time`, a thin wrapper over a `TimeSource` (`now`, `wallMs`, `sleepUntil` of a named `Wait`, which ends once `now()` reaches the instant or rejects when its signal aborts), in whole milliseconds, never through a timer of its own; a bound that gives up on what it bounds does so with `Elapsed`. The timers are the named `waits` of `time.ts`; each has one name, so a test can ask for the sleeper of one wait and nothing else. Wall time is read once at the start and advanced by the monotonic reading, so a call deadline never moves with the system clock.

The test double, `ManualTime`, advances only when a test says so. It counts a sleeper only once it is asleep (`started` says a sleeper began, `untilAsleep` and `untilDue` resolve once one is asleep on the named wait), so a test orders on the condition that a timer is armed and never on time passing. Nothing in the runtime or a test sleeps to synchronise.

## Consequences

Every wait in the runtime is named, so the conformance driver can address the same waits as the Rust SDK. A new timer needs a name in `waits` and a test that holds it open. Millisecond resolution is coarser than the Rust SDK's `Duration`; sub-millisecond remainders of a deadline are carried as nanoseconds in the durations the wire carries, never in a timer.
