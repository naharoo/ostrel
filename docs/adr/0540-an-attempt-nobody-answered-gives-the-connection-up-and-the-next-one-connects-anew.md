# 0540. An attempt nobody answered gives the connection up and the next one connects anew

- Status: Accepted. Amended by [0627](0627-the-bounds-of-a-client-are-settings-and-a-first-rpc-a-node-does-not-answer-is-bounded.md)
- Date: 2026-12-15

## Context

The channel a client shares is lazy and reconnects by itself, but a connection the peer accepted and no longer answers on (a pod that was killed, a half-open connection behind a proxy) stays the connection of every later rpc: HTTP/2 multiplexes the next attempt onto it and it waits as the last one did.

## Decision

An attempt that ended by its own bound (not one a node refused) calls `GatewayRpcs.abandon`, which replaces the shared channel with a new lazy one built from the same endpoint: the rpcs that start after it connect again, resolving the endpoint again, and so may reach another node. A refusal does not abandon the connection: a refused attempt did reach a node.

## Consequences

Rpcs already in flight on the old channel keep it until they end. A burst of timed-out attempts builds one channel each; the old ones close when the last rpc on them ends.
