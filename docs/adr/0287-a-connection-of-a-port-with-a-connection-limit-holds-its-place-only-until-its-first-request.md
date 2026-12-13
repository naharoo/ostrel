# 0287. A connection of a port with a connection limit holds its place only until its first request

- Status: Accepted. Amends [0282](0282-a-data-listener-with-tls-terminates-it-and-one-without-serves-plaintext-and-material-that-cannot-be-loaded-aborts-the-start.md) and [0283](0283-a-connection-past-max-connections-is-closed-as-it-is-accepted-before-a-byte-of-it-is-read.md)
- Date: 2026-12-13

## Context

A connection takes one of the `max_connections` places of its listener as it is accepted. [0282](0282-a-data-listener-with-tls-terminates-it-and-one-without-serves-plaintext-and-material-that-cannot-be-loaded-aborts-the-start.md) bounded only the TLS handshake. Three kinds of connection kept a place for as long as their peer pleased: a plaintext connection that sends nothing (the protocol detection waits for a preface for ever), a TLS connection that completes the handshake and then sends nothing, and any HTTP/1.1 connection, whose header-read timeout never armed. The HTTP/2 keepalive ([0284](0284-the-keepalive-of-a-listener-drives-the-http-2-ping-of-its-connections-on-the-nodes-clock.md)) starts only once an HTTP/2 connection exists. A peer that can open TCP connections to a public listener could fill the limit and lock every caller out.

## Decision

1. **Two bounds, in sequence, both on the node's injected `Clock`.** The TLS handshake keeps its ten seconds. From the end of the handshake (from the accept, for a plaintext listener) a connection has **thirty seconds to deliver its first request** to the service: headers complete, for HTTP/1.1, and the first stream opened, for HTTP/2. A connection that has not is closed and gives its place back.
2. **Once a request has arrived the connection is not bound again.** An HTTP/2 connection is then ended by its keepalive when its peer stops answering; the gateway's own streams (a Responder's session, an Invoke in flight) keep a connection busy legitimately and must not be cut for being quiet.
3. **The bound applies to a listener, which has `max_connections`.** The control port and the ops port have no connection limit, so no place is at stake.
4. The bound is a constant of the node, not a config key: a value an operator could set to infinity would reopen the lockout, and the keys of a listener are the spec's.

## Consequences

- A peer holding connections open without a request holds each for at most thirty seconds (ten before a TLS handshake), and must reconnect to hold on: the limit is no longer a lockout by itself, though a peer that reconnects fast still occupies places for those seconds. Rate-limiting new connections per peer stays with the network layer.
- A legitimate client can be cut if it connects eagerly and then waits more than thirty seconds before its first call; it reconnects on its next call, which the Rust SDK and tonic do, at the price of a connection set-up.
- An HTTP/1.1 connection that sent one request and then idles is not bound by this decision. The gateway speaks gRPC, so HTTP/1.1 is not a path a caller works over; it is recorded in `DEFERRED.md`.
