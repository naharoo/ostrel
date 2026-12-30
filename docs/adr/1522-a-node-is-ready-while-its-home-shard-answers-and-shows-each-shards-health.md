# 1522. A node is ready while its home shard answers, and shows each shard's health

- Status: Accepted. Amended by [1524](1524-the-node-probes-the-shards-together-each-bounded-by-its-own-command-timeout.md)
- Date: 2026-12-28

## Context

The readiness probe asked the Backend for its time, which a router answers from the home shard alone, so a node would have gone unready for a down shard that holds slots of calls it could still serve for the others, and ready for an unprobed one.

## Decision

A node that has a sharded Backend probes each shard separately every `BACKEND_PROBE_INTERVAL`, in order, each probe bounded by the shard's `command_timeout`. It records that the Backend answered when the home shard did, so the node is unready exactly when the home shard does not answer, whatever the others do: the node heartbeat, the contracts, the members and the Backend clock live on the home shard alone. The router already fails the operations of a down shard's slots as not executed and runs the others to their end.

Registering and renewing go to every shard, home shard first. The home shard must answer: if it does not, the call fails as the home shard's error and nothing is registered anywhere. A shard other than the home shard that cannot be reached (an error that is retryable) is skipped: a registration missing on it can only make claims on its slots find fewer Responders, never grant more. A renewal merges the answers of the shards that answered, the earliest expiry for a registration every one of them holds and `Gone` where any says so. A shard that missed a registration therefore answers `Gone` once it is back, which makes the Responder register again on every shard. An error that is not retryable propagates.

The probe's request is counted under the shard's index in `ostrel_backend_requests_seconds` and `ostrel_backend_errors_total` (label `shard`, `all` for a request as the node makes it), `ostrel_backend_shard_up{shard}` is 1 or 0, the router's reclaimed reservations are counted into `ostrel_quota_reservations_reclaimed_total` at each probe, and `GET /api/v1/shards` lists index, endpoint (host and port), slot range and `reachable` or `unreachable` as of the last probe. A shard not yet probed is `unreachable`.

## Consequences

An operator sees which shard is down, and a node serves what it can while the home shard is up; with the home shard down it is unready and a load balancer moves its callers away. The probe loop is sequential, so a probe of a cluster with several unresponsive shards takes up to one `command_timeout` for each; the freshness window of five seconds covers the default two. Per-method request timing by shard for the calls themselves is not recorded: those carry `shard="all"`.
