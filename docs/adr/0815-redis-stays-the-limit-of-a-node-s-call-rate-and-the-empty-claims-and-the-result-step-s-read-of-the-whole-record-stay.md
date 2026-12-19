# 0815. Redis stays the limit of a node's call rate, and the empty claims and the result step's read of the whole record stay

- Status: Accepted
- Date: 2026-12-19

## Context

[`benchmarks/m3.md`](../benchmarks/m3.md) found Redis the next limit of a Session's rate once the conversation was
concurrent: one Responder at 64 in flight gave 1 539.1 calls/s, Redis spent 0.480 to 0.498 ms of CPU per call (about
2 000 calls/s at a saturated core) and ran 9 to 11 `evalsha` per call; four Responders made 2.54 to 2.58 claims per
call, so empty claims remain there. The target of 5 000 unary calls/s per 2-vCPU node
([ADR 0028](0028-performance-targets.md), non-binding) is out of reach on that Redis without fewer scripts and reads
per call. The row named two of them: the empty claims, and the result step's read of the call's whole record.

M8 lowered the Backend's work per call ([`benchmarks/m8.md`](../benchmarks/m8.md), "What the Backend does per call",
measured before the fix of
[ADR 0827](0827-a-seat-claims-only-with-a-credit-it-took-from-its-registration-and-a-claim-in-flight-holds-the-credits-it-asked-for.md)):
over ten storm runs a side, `evalsha` 9.09 to 8.91 per call, `publish` 4.00 to 2.01, Redis script time 535 to 480
microseconds per call in the storm and 513 to 473 in the unary benchmark; at one call in flight, one run a side,
Redis CPU 0.878 to 0.685 ms per call. A
waiting party's poll reads the call's status and not its record
([ADR 0710](0710-a-party-waiting-on-a-call-reads-its-status-and-the-redis-admission-stores-the-facts-of-it-as-fields.md)).
The shipped code runs 1 739.0 and 1 766.3 unary calls/s at 64 in flight, and 1 609.8 and 1 627.1 in the storm
(`benchmarks/m8.md`). The result step still reads the whole record (`complete_attempt` in `ostrel-core`), for the
policy snapshot, the contract identity and the trace of its `init`. Empty claims were not counted again in M8.

## Decision

- Redis on 2 CPUs stays the limit of a node's unary rate, at about 1 700 to 1 800 calls/s with 64 in flight, and the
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
