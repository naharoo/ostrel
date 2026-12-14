# 0354. The TLS reload interval is not bound to the handshake bound

- Status: Accepted. Amends [0348](0348-a-listeners-tls-material-is-read-again-on-the-nodes-clock-and-a-reload-that-fails-keeps-the-old.md)
- Date: 2026-12-14

## Context

[ADR 0348](0348-a-listeners-tls-material-is-read-again-on-the-nodes-clock-and-a-reload-that-fails-keeps-the-old.md) gives its 5 s interval the reason that it is shorter than `TLS_HANDSHAKE_BOUND`, so that a poll cannot outlive a handshake that began before it. The reason has no effect. `serving()` takes the acceptor of a connection when it accepts it, so a handshake always finishes with the material it was accepted with, whatever a poll swaps in meanwhile; and a poll runs in the accept loop beside `accept`, not beside a handshake. The interval and the handshake bound do not meet anywhere.

## Decision

The interval of the reload is a choice and no more: `TLS_RELOAD_INTERVAL` (5 s) is how long a renewed certificate waits to be served, and nothing orders it against `TLS_HANDSHAKE_BOUND`. Either may change without the other. The decision of ADR 0348 stands; only its stated reason is withdrawn, and the comment of the constant says no more than what the constant is.

## Consequences

- A reader who finds the sentence in ADR 0348 is sent here and need not look for a relation between the two constants.
- Nothing in the behaviour changes.
