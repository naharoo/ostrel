# 0815. Redis stays the limit of a node's call rate, and the empty claims and the result step's read of the whole record stay

- Status: Accepted
- Date: 2026-12-19

## Context

[`benchmarks/m3.md`](../benchmarks/m3.md) found Redis the next limit of a Session's rate once the conversation was
concurrent: one Responder at 64 in flight gave 1 539.1 calls/s; in its decomposition runs (1 711 to 1 797 calls/s)
Redis spent 0.480 to 0.498 ms of CPU per call (about 2 000 calls/s at a saturated core) and ran 8.93 to 8.95
`evalsha` per call, against 11.41 with the serial loop before it; four Responders made 2.54 to 2.58 claims per call,
so empty claims remain there. The target of 5 000 unary calls/s per 2-vCPU node
([ADR 0028](0028-performance-targets.md), non-binding) is out of reach on that Redis without fewer scripts and reads
per call. The row named two of them: the empty claims, and the result step's read of the call's whole record.

M8 lowered the Backend's work per call less than first measured ([`benchmarks/m8.md`](../benchmarks/m8.md), "What
the Backend does per call"): over the ten storm runs a side at heartbeat 20 ms, `evalsha` went from 9.09 per call
before M8 to 8.91 before
[ADR 0827](0827-a-seat-claims-only-with-a-credit-it-took-from-its-registration-and-a-claim-in-flight-holds-the-credits-it-asked-for.md)
and 9.03 on the shipped code, and `publish` from 4.00 to 2.01 and then 3.37; Redis script time per call (535 to 480
microseconds in the storm) and Redis CPU at one call in flight (0.878 to 0.685 ms, one run a side) were measured
before ADR 0827 only. A
waiting party's poll reads the call's status and not its record
([ADR 0710](0710-a-party-waiting-on-a-call-reads-its-status-and-the-redis-admission-stores-the-facts-of-it-as-fields.md)).
The shipped code (`a369bc67`, heartbeat 20 ms, two series of five runs) runs 1 741.5 and 1 738.1 unary calls/s at 64
in flight, and 1 596.3 and 1 616.5 in the storm, with 8.98 to 9.04 `evalsha` per call (`benchmarks/m8.md`). The result step still reads the whole record (`complete_attempt` in `ostrel-core`), for the
policy snapshot, the contract identity and the trace of its `init`. Empty claims were not counted again in M8.

## Decision

- Redis on 2 CPUs stays the limit of a node's unary rate, at about 1 600 to 1 750 calls/s with 64 in flight, and the
  target of 5 000 calls/s is not met on it. The target is non-binding (ADR 0028), and the repository claims no rate
  above what its benchmarks measure.
- The result step keeps reading the whole record: what it needs is the call's `init`, which the record holds, and a
  narrower read is a new Backend method on both adapters for a saving nothing here measures. The empty claims of
  several Responders stay: a claim is what tells a registration that the queue holds nothing for it, and no
  measurement since M3 gives their share of Redis's time.
- The row of `DEFERRED.md` is deleted. A measurement that names either cost as a share of Redis's time is what would
  reopen it, by a new ADR.

## Consequences

Sizing on Redis starts from the measured rates above, not from the target. `--only unary`, `--only storm` and the
Redis decomposition of the benchmarks are what would show a change.
