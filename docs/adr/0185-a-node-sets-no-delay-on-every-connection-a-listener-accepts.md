# 0185. A node sets no-delay on every connection a listener accepts

- Status: Accepted
- Date: 2026-12-09

## Context

A unary call with one in flight took 42 ms on Redis and on the memory Backend, at every claim poll interval, against a target of 5 ms at p99 ([ADR 0028](0028-performance-targets.md)). The node serves its listeners through `axum::serve`, whose listener accepts connections with the operating system's defaults, so Nagle's algorithm was on for every connection a Caller or a Responder opened. A small HTTP/2 frame written while an earlier one is unacknowledged waits for that acknowledgement, which the peer delays by about 40 ms.

The sockets on the call's path, by what the locked crates do: the SDK's channels come from `tonic::transport::Endpoint`, whose `tcp_nodelay` defaults to true; a listener served through `tonic::transport::Server` also defaults to true, but the node does not use it; `axum` 0.8 sets nothing; the `redis` crate's `TcpSettings` defaults to `nodelay: false`.

## Decision

- The node sets `TCP_NODELAY` on every connection a listener it serves accepts (`serving.rs`): the data, control and ops listeners alike, which are all served through the same function. A failure to set it is logged at warn and the connection is served.
- There is no configuration key: the spec names none, and nothing a deployment could want is served by Nagle's algorithm on an RPC gateway of small frames.
- The Redis connections are left as they are: setting `nodelay` on them was measured alone and changed nothing beyond noise ([`benchmarks/m2.md`](../benchmarks/m2.md)).

## Consequences

- A unary call with one in flight takes about 1 ms instead of 42 ms ([`benchmarks/m2.md`](../benchmarks/m2.md)).
- A test reads the option back from an accepted connection; no test asserts a time.

## Alternatives considered

- Only the data listeners: the control port carries small requests too, and one rule is simpler than two.
- A configuration key: no operator wants the slower setting.
