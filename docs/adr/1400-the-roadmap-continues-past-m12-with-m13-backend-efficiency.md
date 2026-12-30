# 1400. The roadmap continues past M12 with M13, Backend efficiency

- Status: Accepted. Amends [0040](0040-delivery-workflow.md) and [1200](1200-the-roadmap-continues-past-m10-with-m11-the-milestone-that-measures-ostrel-on-aws.md): `docs/milestones/` lives until M13 is delivered
- Date: 2026-12-24

## Context

The record of v0.2.2 on AWS ([aws-2026-12-23](../benchmarks/aws-2026-12-23.md)) measured the targets of [ADR 0028](0028-performance-targets.md) on three nodes and ElastiCache for Valkey. The Valkey engine thread saturated first in every cell, the nodes stayed far below their reservation, and no target was met: 346 unary calls/s per node at best against 5 000, and at most 10 952 connections opened over three nodes against 20 000 per node, nearly all of them then lost `INTERNAL`.

Reading the Redis scripts against that record found three causes, each proven by code:

- every attempt start reads the call of every running attempt of its group, also for an op with no group limit, so opening N held calls costs about N²/2 commands (27.5 M predicted for the first cell, 26.7 M counted);
- every script evaluates the whole 1 298-line shared library before its body;
- the waiter pass sends two scripts for each waiter, unbatched.

These are defects of cost, not of behaviour, and none is a row of [`DEFERRED.md`](../DEFERRED.md), so no planned milestone takes them. M12, the Postgres Backend, is being built on its own branch and adds no work on them.

## Decision

The roadmap continues with **M13, "Backend efficiency"**, decided by the maintainer on 2026-12-24. M13:

- makes the claim's running count lazy on Redis and the in-memory Backend;
- evaluates the shared library of the Redis scripts once, by Redis Functions or by trimmed scripts, chosen by measurement;
- batches the renewal of waiters into one `wait` request for many waiters;
- paces admissions in the node, so that a burst of new calls is refused `executed: NO` before any Backend command and cannot starve calls already running;
- measures each step on a local Valkey 8.0 and once, at the end, on AWS;
- decides from a measured prototype script whether a thinner Backend port deserves a milestone of its own.

No delivery, safety or security guarantee is traded for speed, and a node never keeps a call's state as its own. The targets stay as ADR 0028 states them.

- [`docs/milestones/M13.md`](https://github.com/naharoo/ostrel/blob/012eb0985/docs/milestones/M13.md) is the plan, with every decision taken in the planning session.
- §31 carries M13's scope and acceptance.
- **M13 is built beside M12, not after it**, an exception to the rule that a milestone starts when the one before it is delivered: the two touch different code, except the `Backend` trait's `wait` and the conformance suite. The plan's rule for that overlap is that a package changing the trait or the suite covers every adapter on `master` when it lands, and that the second of the two to change `wait` carries the change.
- **`docs/milestones/` is deleted when the roadmap is delivered, as [0040](0040-delivery-workflow.md) says, and the roadmap now ends with M13.**
- M12's ADRs start at 1301. To keep two milestones built at once from colliding on a number, M13's start at 1401.

## Consequences

The connections target gets a fix for its known cause and a defence, pacing, against the storm that killed running calls. Unary throughput gets cheaper per call, by an amount M13 measures. If the remaining gap is the single engine thread, M13's last package says so with figures, and sharding or a thinner port becomes a decision taken on evidence.

Two costs follow. The `Backend` trait's `wait` changes shape, which every adapter, Postgres included, must follow. A choice of Redis Functions would change what the operations guide asks of the Backend's ACL. The single AWS run needs a release and the maintainer's apply, as every AWS run does.

## Alternatives considered

- **Move the decisions of call transitions into the core and leave the Backend a store of conditional commits now.** Not taken in M13. It contradicts [§19.1](../spec/19-backend-abstraction.md) rule 1 and [0009](0009-clustering-and-backend.md), and its benefit is unmeasured: much of a transition's cost may be its writes, which no move removes. M13's last package measures it before anyone builds it.
- **Shard the Backend.** Left for later. It is the only lever that gives more than one engine thread, and it is a larger change than the defects found; it gets a `DEFERRED.md` row.
- **Pace admissions only.** Rejected as the whole answer: pacing hides the quadratic claim cost below the bound it sets and leaves it to grow with every held call.
