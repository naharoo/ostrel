# 0748. A throttled token request is counted by the limit that refused it and the Client it concerns

- Status: Accepted
- Date: 2026-12-18

## Context

A request the token endpoint refuses for its limits is a `temporarily_unavailable` answer that concerns no credential, so `ostrel_auth_failures_total` does not count it and an operator cannot see a Client that is throttled. The endpoint has two limits, one for the address a request comes from and one for the Client it authenticates ([`TokenEndpointLimits`](../../crates/ostrel-auth/src/client/token_endpoint_limits.rs)).

## Decision

The limits tell an observer of each request they refuse (`TokenEndpointLimits::observed_by`): a `Throttled::Source` for the limit of an address, and a `Throttled::Client(id)` for the limit of a Client. The one place that refuses is the one that tells, so that both edges and the control port count the same way, and a request that is admitted is told to nobody.

The metric is `ostrel_token_requests_throttled_total` with the labels `limit` (`source` or `client`) and `client`: the Client's id for a Client's limit, empty for an address's. An address is never a label, since a flood from many addresses would make a series each; a Client's id is one of the Clients the node authenticated, which the registry bounds (an auth that admits anyone, which only a dev node has, labels by the id a request claims).

## Consequences

An operator sees which Client is throttled and how often, and that the address limits are being hit, without the cardinality of addresses. What is not built by the package that took this decision: the registration of the metric in the node's registry (`ostrel-core`, `Metrics`) and the one line of the composition root that hands the observer to the limits; both belong to the package that owns that crate in M8, and the row of `DEFERRED.md` says so.
