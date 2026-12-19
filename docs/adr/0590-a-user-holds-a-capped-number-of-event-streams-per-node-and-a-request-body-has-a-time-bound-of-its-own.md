# 0590. A user holds a capped number of event streams per node, and a request body has a time bound of its own

- Status: Accepted. Amended by [0673](0673-the-body-of-a-token-request-has-the-body-read-timeout-of-the-port-that-took-it.md). Amended by [0743](0743-a-user-holds-a-capped-number-of-long-streams-on-a-grpc-listener-of-one-node.md)
- Date: 2026-12-16

## Context

Past authentication an HTTP listener bounded an event stream only by `max_connections` times the streams a connection may have open, and read a request body with no time bound beyond hyper's header read timeout, which covers the headers alone. Any holder of a user token from a trusted issuer could keep as many event streams as the listener has places for, or trickle a body until its connections were spent.

## Decision

- `listeners[].http.max_event_streams_per_user` [SD], default 16: the most event streams one party may hold open on that listener of one node. The default is above what a browser or a script legitimately opens (a few tabs, each with a stream or two) and far below the places a listener has. A zero is refused at load.
- The party is the user, by issuer and subject. A caller with no user is the client it sent a token for, by id. A caller that sent no token of its own, whose client is therefore one every such caller shares, is told by the address of its connection, which is the peer address and not `X-Forwarded-For`: behind a proxy those callers share one party, which can only make the cap bite earlier, never weaken it.
- A request that asks for an event stream (a `GET` of the events of a call with `Accept: text/event-stream`, or an invoke answered as events) opens a slot before its body is read and before anything is admitted or attached. At the cap it is answered `THROTTLED`, executed `NO`, with status 429 and `Retry-After: 1`. The retry is almost always no sooner useful than a stream closing, which the node cannot predict; one second is the smallest honest value. A request that does not ask for a stream, or is refused for another reason, holds no slot.
- The slot is held by the response body, so it is given back the moment the body is dropped (the client left) or has ended (the call did), and never by a task that may be late to notice.
- The cap is per node and per listener: a user may hold the cap on each node and each listener. A cluster-wide cap needs shared state on a hot path and is not built.
- `listeners[].http.body_read_timeout` [SD], default 1m: the longest a request body may take to arrive, as a whole, on the node's clock. It is not a gap between chunks, which a caller sending a byte just inside it would defeat. A body that is still arriving when it ends is answered 400 `INVALID_ARGUMENT` saying so, which is the answer for a body that did not finish for any other reason; a body that is whole when first looked at is read whatever the bound says. A zero is refused at load. It is distinct from the keepalive-derived idle and first-request bounds of the connection, which end a connection that sends nothing: a caller that trickles a body keeps the connection busy.
- The default is long enough for the largest body a listener takes (`caps.max_request_bytes`, 16 MiB) over a link of about 2 Mbit/s and short enough that a connection is not held for minutes by one slow caller.

## Consequences

An authenticated caller can no longer hold a listener's places with event streams beyond the cap, nor with a body that never finishes. A deployment with callers behind one shared address and no token of their own shares one cap. The gRPC edge has no such cap on long `Invoke` streams; that stays a row of the deferred list.
