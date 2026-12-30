# 0096. The end-to-end harness: a manual clock, typed config, and the frames a scenario writes

- Status: Accepted. Amends [0094](0094-the-end-to-end-harness-node-processes-on-redis-in-one-test-binary.md). Amended by [0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md), [0132](0132-under-an-injected-clock-a-script-runs-at-the-latest-time-any-script-of-its-prefix-was-given.md), [0177](0177-a-cluster-on-a-manual-clock-can-stand-still-between-its-advances.md)
- Date: 2026-12-05

## Context

[ADR 0094](0094-the-end-to-end-harness-node-processes-on-redis-in-one-test-binary.md) built a harness that starts one fixed shape of cluster and talks to it through the SDK. The scenarios of the second milestone need what that harness cannot do: dedup windows, backoff bounds, `stop_grace` and a thirty-minute call are slow or loose in real time; a second client, another `authz`, a rotated signing key and a federated issuer need a config no scenario writes by hand; protocol robustness needs frames the SDK never writes; and cancels and acknowledgements need to be lost one at a time. 0094 said the `test-clock` feature of the Redis adapter "is a build feature that no node binary honours, and wiring it through an entry point would change what the binary under test is".

## Decision

**A manual clock the suite's own node binary reads.** `ostrel-e2e-node` calls the entry point of `ostrel`, as before. When its environment names a clock file (`OSTREL_E2E_CLOCK_FILE`), it first installs a process clock in the Redis adapter, which exists only under the `test-clock` feature and which `RedisBackend::connect` reads in place of Redis `TIME`. The clock is the system time plus an offset kept in that file. A scenario moves it with `Cluster::advance_clock`, which adds to the offset by writing the file whole. Every node reads the same file, so all nodes and the time the Backend takes from them move together and at once, and time still passes by itself between advances. Nothing in the `ostrel` crate knows of a clock that a test moves: `ostrel serve` installs none, so it reads Redis `TIME` in any build.

It is opt-in per cluster (`ConfigOptions::manual_clock`). A cluster without it behaves as before, including Redis's own key expiry, which is off under an injected clock: there the sweeps expire keys.

**What the clock does not reach at once.** A node keeps the offset between its own system clock and Backend time and refreshes it every `BACKEND_TIME_REFRESH_INTERVAL` (ten seconds). A timestamp the node computes itself from that offset, such as the deadline of a call it admits, follows an advance when the node next refreshes. Everything the Backend decides from its own time, the expiry of a deadline, a lease, a wait or a result, follows at once. A scenario that admits a call after an advance and needs its deadline in the new time has to wait for that refresh until `ostrel` can say otherwise; [M2.md](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md) holds the row. An advance larger than a responder's `lease_ttl` also ends the lease, so a scenario that keeps a responder alive through an advance gives it a `lease_ttl` longer than the advance.

**Typed config.** A scenario sets the clients (each with its own secret), the `authz` rules, the token lifetime, the signing keys, a federated issuer, further control principals and their roles, payload limits, and the drain and housekeeping timing as values (`ConfigOptions`, `Timing`), not as YAML. Their defaults render the config every cluster has had. A combination that cannot make a cluster (two clients of one id, no active signing key, a federation no client lists, an admin demoted, a heartbeat beyond a third of the lease, an interval of zero) is refused by `Cluster::start` with its own error before anything starts.

**Frames a scenario writes.** `RawClient` takes its token from the token endpoint as the SDK does, opens the caller, attach and responder streams with the generated types, and lets a scenario send any frame in any order and read what comes back, with every wait bounded and named.

**Frames a scenario counts and swallows.** `FrameRelay` is a gRPC service on the generated types of the gateway that forwards every rpc to a node. It counts each frame by rpc, direction and kind (the name of the variant in the protocol), and drops the next frame of a kind a scenario armed, once. It is exact where the TCP relay `Proxy` is not, and the two stay: `Proxy` cuts and redirects connections, `FrameRelay` reads them. It forwards the credentials of the caller and the status a node refused with.

**A third example contract.** `acme.shipping.v1` sets no idempotency key, which a node of this release requires of an op it serves, and has a declared error and an op pinned to a group the caller names. The e2e warehouse serves it when its command line says so (`--shipping`) and answers as the parcel id scripts: the label, the declared error, an error type the op does not declare, or bytes that are no label. Its handlers are written by hand, not through the generated trait, because a responder of the trait can answer only what its op declares.

## Consequences

A scenario that depends on time, on a rotated key, on a lost frame or on a frame the SDK cannot write is now a few lines. The `test-clock` feature of the Redis adapter gains one function pair that installs and removes a process clock; the adapter has no other change.

`ostrel-e2e` builds the Redis adapter with `test-clock`, so a build that includes it links the hook into every binary of that build, `ostrel` included, which installs nothing. A build of `ostrel` alone (`cargo build -p ostrel --release`) has no hook.

The lag of a node's own timestamps behind an advance is a limitation of the harness that closes only with a change to the node itself, in `ostrel` or `ostrel-core`.

## Alternatives considered

- **A `test-clock` feature in `ostrel` that picks the clock.** Rejected: the binary operators run would then carry a test seam of its own.
- **A clock that advances through a control endpoint of the node.** Rejected: it needs a route in every node that exists only for tests.
- **An HTTP/2-aware relay.** Rejected for the pass-through service: reading HTTP/2 frames and gRPC messages by hand duplicates what the generated types already do exactly.
