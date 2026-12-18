# 0320. An HTTP/1.1 connection that idles between requests is bound by the keepalive of its listener

- Status: Accepted. Amended by [0589](0589-a-first-request-whose-header-is-incomplete-has-the-first-request-bound-whatever-the-idle-bound-is.md)
- Date: 2026-12-14

## Context

[ADR 0287](0287-a-connection-of-a-port-with-a-connection-limit-holds-its-place-only-until-its-first-request.md)
frees the place of a connection that sends no request, and the HTTP/2 PING of a listener ends a peer that stops
answering. An HTTP/1.1 connection that has sent one request and then idles has no end, and it holds a place under
`max_connections`. While the only edge was gRPC, HTTP/1.1 was no path a caller worked over; an `http` listener
makes it the usual one. The keepalive of a listener has a `timeout` and an `interval`, and the spec gives no
separate key for an idle HTTP/1.1 connection.

## Decision

A data listener ends an HTTP/1.1 connection that waits for its next request for longer than the `interval` plus
the `timeout` of its `keepalive` (thirty seconds by default), which is as long as the listener waits on an HTTP/2
peer that is silent. The bound is hyper's header read timeout on the node's `Clock`: it starts when a response
has been written, and again with each request, and it also ends a request whose headers do not arrive in the
time. A response that is still being written, such as an event stream, is no wait for a request. The control
port and the ops port set no bound.

## Consequences

A peer needs a request every thirty seconds on each connection to hold a place; a client that keeps connections
for longer than that connects again, as it must when the node drains. No new config key: a key may be added
when an operator needs the two bounds apart. This closes the deferred row of the idle HTTP/1.1 connection.
