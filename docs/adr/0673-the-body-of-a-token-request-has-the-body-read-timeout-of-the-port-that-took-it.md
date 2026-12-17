# 0673. The body of a token request has the body read timeout of the port that took it

- Status: Accepted. Amends [0590](0590-a-user-holds-a-capped-number-of-event-streams-per-node-and-a-request-body-has-a-time-bound-of-its-own.md)
- Date: 2026-12-17

## Context

[0590](0590-a-user-holds-a-capped-number-of-event-streams-per-node-and-a-request-body-has-a-time-bound-of-its-own.md) gives a request body of the HTTP edge `http.body_read_timeout`. The token endpoint, which every data listener and the control port serve and which needs no credential, read its body under the size limit only: a caller that sent a `Content-Length` and then nothing held a connection place for ever, one per source charge per connection.

## Decision

- The token handler reads its body as a whole within the `http.body_read_timeout` of the listener that took it, on the node's clock, with the one routine the HTTP calls use. A body still arriving when the time ends is answered 400 `invalid_request` saying it did not arrive within the body read timeout of the listener; a body whole when first looked at is read whatever the bound says.
- A `grpc` Listener, which sets no `http`, and the control port give the default of the key (1 m).

## Consequences

An unauthenticated caller that trickles a token request body no longer holds a place for longer than the bound.
