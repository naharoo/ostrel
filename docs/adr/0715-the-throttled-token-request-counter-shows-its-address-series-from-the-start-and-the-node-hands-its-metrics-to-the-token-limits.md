# 0715. The throttled token request counter shows its address series from the start and the node hands its metrics to the token limits

- Status: Accepted. Amends [0748](0748-a-throttled-token-request-is-counted-by-the-limit-that-refused-it-and-the-client-it-concerns.md)
- Date: 2026-12-19

## Context

[ADR 0748](0748-a-throttled-token-request-is-counted-by-the-limit-that-refused-it-and-the-client-it-concerns.md) decided the metric `ostrel_token_requests_throttled_total` (labels `limit` and `client`) and left its registration and the handover of the observer to the package that owns `ostrel-core` and the composition root. Two facts shape the rest: a counter family with no series shows neither its `TYPE` line nor a sample, and the table of the metrics spec is the list of every metric a node exposes (a test of core fails on one it does not list), with the labels it allows.

## Decision

- The metric is a row of the spec table, `limit`, `client`, `node`, and `Metrics::token_request_throttled(Throttled)` counts it. The series of the address limit (`limit="source"`, `client=""`) is created with the registry, at zero, so that the metric shows from the first scrape, as an op's other dispatch counter shows at zero beside the one counted. A Client's series is made by the Client's first refusal; no Client id is created ahead.
- `client` is a label of this metric alone. The standing rule that no label identifies a caller yields for it, on 0748's reason (a Client id is one of the Clients the registry holds); a core test keeps the label off every other metric. A dev node, whose auth admits any id a request names, labels by that id as 0748 said.
- The composition root makes the node's metrics before it builds the client auth, and hands the observer `|throttled| metrics.token_request_throttled(throttled)` to the `TokenEndpointLimits` the auth builds, on a serving node and on a dev or embedded one.

## Consequences

An operator sees which Client is throttled and how often, and that the limit of an address is being hit. The node id and the registry exist a few steps earlier in the start; the node still announces itself where it did.
