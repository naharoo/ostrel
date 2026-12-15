# 0492. A node samples every five seconds on a lease of fifteen, and a holder that cannot read removes its series

- Status: Accepted. Amended by [0500](0500-a-holder-shows-its-reading-for-ten-seconds-after-it-asked-for-its-lease-whatever-the-backend-has-not-answered.md)
- Date: 2026-12-15

## Context

[§7](../spec/07-configuration.md) has no `housekeeping` key for sampling: `poll_interval` is the fallback polling of calls and queues, `reaper_interval` and `sweep_interval` are other loops. A stale gauge is worse than none, and a holder can fail in four ways: its Backend path fails to ask for the lease, the lease is another node's, its read of the counts fails, or the node stops.

## Decision

A fixed interval and ttl `[SD]`, constants of the core, as the heartbeat of a node lease is: `SAMPLE_INTERVAL` is 5 seconds and `SAMPLER_LEASE_TTL` is three intervals, 15 seconds, so a holder survives two turns it could not deliver. The sampler waits on the node's clock, asks for the lease at once at start and on every interval, and the node asks once more before it says it is ready, so a holder exposes its series by readiness.

On each turn a node asks for the lease. If it holds it, it reads the counts and shows them. If another node holds it, or the node could not ask, it shows none of the four series. If a holder's read fails it removes its series at once and releases the lease, so that a node whose path to the Backend works can take it. On a stop of the housekeeping (a drain) the holder removes its series and releases the lease; the next node takes it at its next turn.

How soon the series of a failed holder go: a holder that fails to ask or to read removes them in that turn, never later than one interval after the failure (5 s); a holder that dies without releasing leaves no process to expose them, and the standby takes the lease and exposes its own at its first turn after the lease has ended, at most the ttl plus one interval (20 s) after the last renewal.

## Consequences

A series shows a reading at most one interval old. A scrape never sees two nodes' readings of one fact. A holder whose event loop is blocked cannot remove its own series; the lease still passes after the ttl and the process is not serving scrapes either.
