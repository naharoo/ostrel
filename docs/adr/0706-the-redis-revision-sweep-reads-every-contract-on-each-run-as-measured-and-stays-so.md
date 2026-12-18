# 0706. The Redis revision sweep reads every contract on each run, as measured, and stays so

- Status: Accepted
- Date: 2026-12-18

## Context

`sweep_revisions` walks the whole contracts log and lists each contract's stored revisions in one atomic script, stopping only when its batch is met ([ADR 0410](0410-a-revision-sweep-deletes-the-oldest-revisions-of-a-contract-first-up-to-its-batch-and-two-nodes-delete-each-once.md)). M7d measured a run that finds nothing ([`benchmarks/m7.md`](../benchmarks/m7.md)): 7.3 ms at 1 000 contracts, 30.7 ms at 5 000, 137.9 ms at 20 000, about 7 microseconds a contract, holding Redis for that long once a sweep interval (30 s by default). The deferred row asked whether an index of the contracts that hold revisions beyond the retained count should replace the walk.

## Decision

The full walk stays. Its cost is measured, linear and small against the interval (0.02 % of Redis's script time at 1 000 contracts, 0.5 % at 20 000, a registry no deployment has), and the index that would remove it has a defect the walk does not: it must be maintained at push time with the retention in force then, so lowering `registry.retained_revisions` afterwards would leave the contracts between the two counts unswept until their next push, a silent growth of what the Backend keeps. A walk cannot get that wrong. A registry large enough for the walk to matter is the case that reopens this decision, with its own measurement.

The deferred row is deleted. The decision is permanent until a measurement of a registry of tens of thousands of contracts says otherwise.

## Consequences

A Redis script of a few milliseconds a thousand contracts every sweep interval stays, as the row said it would. `registry.retained_revisions` keeps meaning what it says the moment it is changed.
