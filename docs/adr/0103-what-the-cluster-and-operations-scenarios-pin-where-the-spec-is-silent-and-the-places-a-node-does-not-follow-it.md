# 0103. What the cluster and operations scenarios pin where the spec is silent, and the places a node does not follow it

- Status: Accepted. Amended by [0114](0114-the-node-retries-an-admission-as-the-calls-retry-rule-says-where-the-policy-retries-throttled-or-unavailable.md) on what a long outage does to an attempt whose responder lives
- Date: 2026-12-05

## Context

The last stage of the end-to-end scenarios (a node dying between the steps of a call, a Backend that stops answering, the token endpoint, a federated issuer, a key rotation, the control port, the log, the counters, `ostrel dev` and the protocol) found places where the spec does not say what a party is answered, and places where a node of this release does not do what it says.

**What a caller is told when its node loses the Backend while it waits.** [§22.6](../spec/22-clustering-reapers.md) says a call goes on through a Backend outage and that leases may expire during a long one. It does not say what the stream of a caller whose node could not read the call is answered. The node ends it with a gRPC status `INTERNAL` and the detail `internal error`, which the SDK reports as `INTERNAL`, `executed` `UNKNOWN`, with no call id, although the call is running and ends later by its own rules.

**What a long outage does to an attempt whose responder lives.** [§22.6](../spec/22-clustering-reapers.md) says `RESPONDER_LOST` once the reapers run again. A responder whose Session broke during the outage resumes and re-homes the attempt, which renews its lease; whether the reaper or the resume reaches the lease first decides between `RESPONDER_LOST` and a call that goes on. In a scenario that held the handler until the outage was over, the call went on to its deadline: the node recorded no result, and the call ended `DEADLINE_EXCEEDED` with the responder alive.

**What a push that changes nothing answers.** [§9.5](../spec/09-registry.md) names the write and not the case where the revision is already the latest: the control port answers `200` with the revision and the hash it already holds, writes no revision and says "compatible with revision N" in the diff summary.

**Who may check a contract.** [§29](../spec/29-control-plane.md) lets a viewer check "subject to ownership". With an ownership rule that names one principal, a principal that does not satisfy it, of any role, is refused a check and a push alike, `403` `NOT_OWNER`; a package no rule names is the admin's, `ADMIN_ONLY`; `force` needs an admin, `FORCE_REQUIRES_ADMIN`.

**How long a token is honoured.** [§25.1](../spec/25-auth.md) accepts `exp` within `clock_skew`, 30 s by default, which the access tokens a node grants follow too: a call with a token that expired less than that ago is admitted.

**What `Invocation.trace` carries.** [§28.1](../spec/28-observability.md) has the responder given the attempt span. Spans are not emitted in this release ([DEFERRED.md](../DEFERRED.md), span ids), so the responder is given the trace context the caller wrote, its span id included.

## Decision

**The scenarios pin each as the node does it,** and a change to one is a product decision of the work package that makes it:

- A caller of a node that lost the Backend while it waited ends `INTERNAL/UNKNOWN`; the call is read afterwards with `GetCall`. After a Backend that did not answer for longer than a lease, the cluster is ready again and serves a new call.
- A push of the bytes the cluster holds answers the held revision and writes none, so the next change is the next number.
- Ownership and roles are pinned as the paragraph above says.
- A token is honoured for the clock skew past its expiry, and a Session's token is checked against its expiry itself.
- A caller's trace id reaches the responder; the span id is not pinned.

**The long outage with a live responder is not pinned beyond what is deterministic:** every node's `/readyz` follows the outage down and back up, `/livez` stays `200`, and the cluster serves a new call afterwards. The call that was in flight is a row in [M2.md](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md), because the outcome is not the spec's and a fix belongs with the redelivery rules.

**A drain that outlasts a node's lease is not written.** A node closes every Session and call stream at the start of a drain, so a drain lasts as long as the slowest open connection, which no client the harness has keeps open. The row is in [DEFERRED.md](../DEFERRED.md).

## Consequences

A scenario of the log reads the nodes at debug level, because a call that ends normally leaves no line of its own at the default level; the lines a call has at debug carry `call_id`, `op`, `client_id`, `tenant` and, where the caller gave one, `trace_id`, and none of `group`, `attempt`, `outcome` or `span_id`.

The harness gains a signing key set per node, a node binary run as an operator runs it, a dev node, Valkey as the server, a contract changed with the content hash a registration of it needs, and a responder that takes its tokens from a server the scenario cuts.

## Alternatives considered

- **Failing the scenarios that pin a place a node does not follow the spec.** They would stop the suite for work that belongs to a later work package, and what they pin is the guarantee that holds today (a caller never told `executed NO` of a call that may run).
- **Fixing the stream of a caller whose node lost the Backend to end by re-attaching.** The SDK would have to tell an `INTERNAL` that ended the call from one that did not, which the wire does not carry; it is a change of the protocol.
