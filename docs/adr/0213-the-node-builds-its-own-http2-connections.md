# 0213. The node builds its own HTTP/2 connections

- Status: Accepted
- Date: 2026-12-09

## Context

`max_concurrent_streams_per_connection` was parsed, validated and applied by nothing. The ports were served by `axum::serve`, which builds each connection itself and exposes no HTTP/2 setting. Read from a raw client, a data listener advertised no stream limit in its SETTINGS: a connection could carry any number of streams, each with a watch of its call.

## Decision

The node owns its accept loop. It accepts on the bound socket, sets no-delay, counts the connection, and serves it with the auto connection builder of `hyper-util` (`server-auto`), the same builder `axum::serve` uses, so HTTP/1 and HTTP/2 are served as before. Each request carries the peer address as a `ConnectInfo<SocketAddr>` extension, which the Admin API's audit records and the token endpoint's limits read. A stop makes the loop drop its listener, tell every connection to finish (`GracefulShutdown`) and wait for them; the node's cut of its connections at the end of the drain bound is unchanged. One implementation serves the data, control and ops ports.

A data listener passes its `max_concurrent_streams_per_connection` to the builder, so the limit is in its SETTINGS and a stream past it is refused by the transport with `REFUSED_STREAM`, before any frame of it is read. The control and ops ports have no key and advertise a fixed limit of 100 concurrent streams per connection, a named constant, because the ops port takes connections with no client authentication, and a connection to it must not hold an unbounded number of streams. The number 100 is a choice where the spec was silent. `hyper` and `hyper-util` become direct dependencies, and `tower` for `Service::call` on the router.

## Consequences

The accept loop is code the node maintains: accept errors that belong to one connection are skipped, others are logged and waited out for one second, as `axum::serve` does. A client past the limit is refused instead of queued by the server, which the caller's SDK must treat as a request never written.

## Alternatives considered

- Keep `axum::serve` and put the limit in a tower layer: rejected, a layer sees a request after the stream was accepted, and the stream count is a transport setting.
- Apply the limit through `tonic::transport::Server`: rejected, the ports are served by axum routers, not by tonic's server.
