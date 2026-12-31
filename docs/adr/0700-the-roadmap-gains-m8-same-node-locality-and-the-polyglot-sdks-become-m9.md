# 0700. The roadmap gains M8, same-node locality, and the polyglot SDKs become M9

- Status: Accepted
- Date: 2026-12-16

Numbered out of band: M7 is in flight and holds the numbers from 0562 onward on its branch, so this ADR, written on `master`, takes 0700 to collide with none of them. M8's own ADRs are numbered from the first free number after M7's last when M8 starts.

## Context

The maintainer examined the deployment topology on 2026-12-16: when a caller and a Responder are connected to the same node, the call still pays about five Backend round trips and two pub/sub waits, because the queue notification, the claim race and the completion notification go through the Backend even where the node is talking to itself. Three shapes were considered for making that case cheap. An in-memory path that skips the Backend breaks what the guarantees are made of: dedup, exact quotas, re-attach by call id from any node ([§22.6](../spec/22-clustering-reapers.md)), at-least-once redelivery, the reapers, audit and encryption at rest are all properties of the call record's transitions happening in the Backend. A node-to-node mesh (direct connections between nodes, the Backend demoted to persistence) repeals rule R2 of [§3.4](../spec/03-architecture.md) and turns every arbitration the Backend serialises — first-wins completion, the dedup claim, quota exactness, lease stale checks — into a distributed-consensus problem, for a saving the synchronous state writes cap anyway. What remains is steering and signalling: the Backend already records where every registration lives, `members` just does not say it, and a notification a node sends itself is a round trip rule R3 never required.

## Decision

A new milestone **M8 — Same-node locality** enters the roadmap between M7 and the polyglot SDKs, which become **M9**; [spec §31](../spec/31-milestones.md) carries M8's scope and acceptance and [`docs/milestones/M8.md`](https://github.com/naharoo/ostrel/blob/6ec5b1dc6/docs/milestones/M8.md) its plan, approved by the maintainer on 2026-12-16. M8 keeps every state transition in the Backend and changes steering and signalling only: `members` reports the asking node's slice of each group, `ANY` group selection weighs a locally served eligible group by a configured weight (default off), a combined dispatch-and-claim transition enqueues and claims for a local registration in one atomic step — precondition-checked so nothing jumps a queue, degrading to a plain `dispatch` — and a node wakes its own attachments after its own `complete`, a hint beside the notification and the poll, which stay the guarantee. The deployment topology is unchanged: a stateless Deployment, no node-to-node connections, rules R1 to R6 as they stand.

[ADR 0133](0133-the-roadmap-after-m2-rescoped.md) is not edited: it recorded the roadmap as it was decided then, and its "M8" reads as today's M9. Its reasoning holds — the polyglot SDKs still come after every milestone that can change a frame, and M8 changes no frame: the wire protocol and the SDKs are untouched, so inserting M8 before the SDK milestone keeps that ordering true.

## Consequences

The same-node case gets cheap (three Backend round trips, no pub/sub wait on the happy path) without weakening a delivery, safety or security guarantee, and the locality hit rate is a steering property rather than a 1-in-R accident, measurable by the milestone's counters. The Backend port grows one method and one reported slice, both conformance-tested on both adapters. The polyglot SDKs ship one milestone later. The same-node stream bypass stays a non-goal of [§1.3](../spec/01-product-overview.md), the most valuable candidate for a later milestone once M8's steering makes "both parties local" common. Everything that referenced the SDK milestone as M8 — [§31](../spec/31-milestones.md), [§4.1](../spec/04-repository-crates-build.md), [`ARCHITECTURE.md`](../ARCHITECTURE.md), [`milestones/README.md`](https://github.com/naharoo/ostrel/blob/012eb0985/docs/milestones/README.md), M7's plan — now says M9.

## Alternatives considered

- **An in-memory path that skips the Backend for same-node calls.** Rejected: it forfeits dedup, exact quotas, re-attach, redelivery, the reapers' coverage, audit and encryption at rest for exactly those calls, and on the memory Backend the single-node deployment is already in-memory, so it would only ever run where durability is the point.
- **A node mesh with the Backend as a persistence layer.** Rejected: the Backend is the serialisation point, not a store; asynchronous persistence loses acknowledged state on a crash (worse than the documented Redis failover window), and the mesh can only ever save the notification hops, which are hints.
- **Session affinity at the edges to raise colocation.** Rejected: it erodes the stateless node (goal G7) and is unnecessary — steering by the Backend's own placement knowledge reaches near-total locality once a group has about as many registrations as there are nodes.
- **StatefulSet identities and a headless Service for peer discovery.** Rejected: nothing needs stable identity; placement flows through the Backend's node and registration records, and `node_id` stays fresh per process start by design.
