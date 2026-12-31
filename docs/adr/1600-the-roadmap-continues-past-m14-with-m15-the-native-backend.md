# 1600. The roadmap continues past M14 with M15, the native Backend

- Status: Accepted. Amends [0040](0040-delivery-workflow.md) and [1500](1500-the-roadmap-continues-past-m13-with-m14-sharding-the-backend.md): `docs/milestones/` lives until M15 is delivered; amended by [1580](1580-the-control-plane-of-the-native-backend-is-kept-in-a-control-store-in-postgres-and-not-in-an-object-store.md) where it keeps the control plane's durability in an object store
- Date: 2026-12-27

## Context

M14 ([ADR 1500](1500-the-roadmap-continues-past-m13-with-m14-sharding-the-backend.md)) gives Ostrel a slot map, routing and a reservation protocol over N external Valkey or Redis instances. Those instances stay a dependency to run, to size and to keep available, and they set a ceiling of their own: one engine thread per shard, and a failover that Ostrel does not drive. The maintainer's native-Backend discussion of 2026-12-27 asked whether Ostrel can hold its shared state itself, in the nodes, with three copies of every shard kept by Raft, and remain as simple to deploy as one Deployment.

Whether that is worth building depends on figures nobody has: the added latency of a call whose commit crosses zones, the throughput of a node against M14's sharded Valkey at equal resources, the memory a held call costs, the idle cost of many Raft groups in one process, and which Raft library fits. It also reverses a rule: [R2](../spec/03-architecture.md) and [0009](0009-clustering-and-backend.md) say shared state lives in the Backend.

## Decision

The roadmap continues with **M15, "The native Backend"**, working name **native**, planned now and **prototype-gated**, decided by the maintainer on 2026-12-27. The plan is [`docs/milestones/M15.md`](../milestones/M15.md).

- **WP0 is a one-process prototype with decision ADRs.** Build packages start only after the maintainer reviews WP0's record and approves or re-scopes it.
- **WP0 must close six questions**, each a measured figure or a decision ADR: (1) the added latency of a unary call on a one-shard, three-node, one-process-each cluster with injected inter-zone round-trip time, against the 5 ms p99 target; (2) unary throughput per node against M14's sharded-Valkey figure at equal node resources; (3) memory per held call; (4) the idle cost of 64 Raft groups on one node; (5) the Raft library comparison (groups per process, learners, snapshots, testability with a controlled clock, licence), closed as an ADR; (6) the read-correctness mechanism, lease-based local reads or read-index, closed as an ADR.
- **The design is settled as the starting point WP0 measures**: 64 shards of three copies, one metadata Raft group, durability of the control plane only through an object store, a cluster identity marker with automatic resume after a restored total loss, mTLS between peers, a node known by its id and never its address, one plain Deployment.
- **R2 and ADR 0009 are amended by M15, not by M14**: M14's shards are external engine instances and R2 holds in M14. The amendment is an ADR of M15's build, taken if WP0 is approved.
- **The peer port needs an exception in the dependency rules**, recorded as an ADR when it is built; this decision changes no quality configuration. WP0's prototype crate needs its own entry in the dependency rules, requested of the maintainer when WP0 starts.
- M15's implementation ADRs start at 1601.

## Consequences

If WP0 approves, Ostrel can remove the external engine ceiling and the external engine instances from its deployment; if it does not, the cost is one prototype and its record, and M14's sharded adapter stays the scaling path. M15 inherits from M14 the slot, routing and reservation machinery, and takes on what M14 left out: live resharding by Raft learners or layout-versioned dual-running, and failover of a shard.

A total stop of every node loses in-flight call data. The control plane survives (contracts and keys with no loss, audit with a window of minutes), because it is restored from the object store. Three zone-spread copies protect every partial failure.

## Alternatives considered

- **Build the native Backend without a prototype.** Rejected: five of the six open questions are measurements that can falsify the design, and a build is far larger than the prototype.
- **Persistent volumes and a StatefulSet.** Rejected for the control plane's durability: an object store keeps the deployment a plain Deployment, and in-flight call data is not worth a volume.
- **Stop at M14.** Possible, and the outcome if WP0 is not approved.
