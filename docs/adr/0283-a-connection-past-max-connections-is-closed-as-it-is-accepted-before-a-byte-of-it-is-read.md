# 0283. A connection past `max_connections` is closed as it is accepted, before a byte of it is read

- Status: Accepted. Amended by [0287](0287-a-connection-of-a-port-with-a-connection-limit-holds-its-place-only-until-its-first-request.md), [0288](0288-a-listener-that-is-full-says-so-once-then-counts-the-connections-it-refused-each-ten-seconds.md)
- Date: 2026-12-13

## Context

`max_connections` of a listener was parsed and validated and applied nowhere ([§7](../spec/07-configuration.md)). [§31](../spec/31-milestones.md) asks that a connection past it is refused and that the connections already open are not disturbed.

## Decision

- Each listener holds a counter of its own, set to `max_connections`. A connection takes a place as it is accepted from the socket; with none free it is closed at once, with nothing read from it, before any TLS handshake and before any HTTP/2 stream, and a warning names the peer. The connections open are not touched.
- The place is given back before the connection stops counting as open, so a port with nothing open has every place free.
- The limit is of one listener: the connections of another listener, of the control port and of the ops port do not count against it.
- A connection is counted from accept, so one that has not finished its TLS handshake holds a place until it does or until the handshake bound of [0282](0282-a-data-listener-with-tls-terminates-it-and-one-without-serves-plaintext-and-material-that-cannot-be-loaded-aborts-the-start.md) ends it.

## Consequences

The client of a refused connection sees the connection closed (or reset under its own writes), which is what a full backlog would show it; it is told nothing at the HTTP/2 level because nothing of its connection is read. The default of 10 000 keeps the limit out of the way of every deployment that did not ask for it.
