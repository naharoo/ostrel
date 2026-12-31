# 1200. The roadmap continues past M10 with M11, the milestone that measures Ostrel on AWS

- Status: Accepted. Amends [0040](0040-delivery-workflow.md) and [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md): `docs/milestones/` lives until M11 is delivered. Amended by [1300](1300-the-roadmap-continues-past-m11-with-m12-the-postgres-backend.md): it lives until M12 is delivered
- Date: 2026-12-21

## Context

[ADR 0028](0028-performance-targets.md) sets three targets: at most 5 ms of p99 latency added to a unary call in-cluster with Redis, at least 5 000 unary calls/s per 2-vCPU node, and at least 20 000 concurrent connections per node. It also requires a harness that runs against a Redis comparable to ElastiCache `cache.t4g.medium`. Every record in [`docs/benchmarks/`](../benchmarks/) from M2 to M8 was measured on one laptop's Docker VM or an aarch64 build container, against a Redis container capped at 2 CPUs and 3 GiB. The records list what that leaves unmeasured: x86_64, more than one node, a caller and a Responder on different nodes, a Backend across a real network, and a real managed instance.

None of these gaps is a row of [`DEFERRED.md`](../DEFERRED.md). They exist only as "Not measured" sentences in the records, so M10, whose scope is exactly the deferred rows, does not take them. No other milestone does either.

The harness, `ostrel-bench`, cannot reach those gaps as it stands. It starts its own nodes as child processes and its own Redis in a container, and it reads each node's process through `/proc`.

## Decision

The roadmap continues past M10 with **M11, "Measured on AWS"**, decided by the maintainer on 2026-12-21. M11 adds two things:

- the harness's **remote rig**, which reaches an already-running deployment through its endpoints and credentials alone;
- an AWS deployment for that rig to measure, the **bench environment**. It is written in OpenTofu, kept in this repository, and holds nothing that identifies the account it is applied to.

M11 then runs a fixed matrix on the bench environment and commits the record. It adds no protocol, frame, capability or product behaviour, and the performance targets stay as ADR 0028 states them.

- [`docs/milestones/M11.md`](https://github.com/naharoo/ostrel/blob/76bd2d6a4/docs/milestones/M11.md) is the plan, with every decision taken in the planning session.
- §31 carries M11's scope and acceptance, as it does for every milestone.
- M11 starts after M10 is delivered, which is the ordinary rule for a milestone. Its measurement package also waits for the maintainer to apply the bench environment, because only the maintainer applies infrastructure to an AWS account.
- **`docs/milestones/` is deleted when the roadmap is delivered, as [0040](0040-delivery-workflow.md) says, and the roadmap now ends with M11.**
- M10's ADRs take numbers from 1053 upwards as its packages land. To keep two milestones built on separate branches from colliding on one number, M11's ADRs start at 1201.

## Consequences

The targets get their first measurement on hardware a reader can name and rent. A gap a record states then has an owner that exists. `docs/milestones/` survives one more milestone.

Two costs follow. The repository gains infrastructure code that CI can only check with mocked providers, never by applying it. Every measurement also costs the maintainer an apply, a destroy, and the time between them. The plan answers the first cost by putting the environment's invariants in `tofu test`, which is part of `just ready`. It answers the second by making the environment short-lived and its teardown one recipe.

## Alternatives considered

- **Fold the work into M10.** Rejected. M10's scope is the deferred rows and the two clauses the first tag proves, and [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md) bars it from taking anything else.
- **Run the harness as it is on one large EC2 host.** This would measure x86_64 with less noise, but none of the other gaps: there would be no real network to the Backend, no managed instance and no second node. It stays possible: the local rig runs on any Linux host.
- **Keep the infrastructure in a private repository.** Rejected. The harness's remote rig and the environment it measures change together, and keeping them in one repository keeps them in step. Gitignored variables and a guard in the gate keep every account detail out of the tracked files.
