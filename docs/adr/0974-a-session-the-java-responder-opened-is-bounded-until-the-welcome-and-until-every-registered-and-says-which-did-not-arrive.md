# 0974. A Session the Java responder opened is bounded until the Welcome and until every Registered, and says which did not arrive

- Status: Accepted
- Date: 2026-12-20

## Context

The Rust responder bounds the opening of the Session rpc (`sdk-session-open`, 2 s doubling to 10 s) and the silence of the node once it is welcomed (the lease ttl, read at each heartbeat). Between the two it waits without a bound twice: for the first frame of a Session whose rpc the node answered, and for the `Registered` of a registration the node holds no answer to while it goes on acknowledging heartbeats. A node that answers the headers and then says nothing, or that never registers, leaves a responder that is registered with no one and never says so.

## Decision

Both waits are bounded on the injected clock, and each failure names what did not arrive:

| Wait | Bound | Wait name | The Session ends with |
|---|---|---|---|
| the first frame after the rpc was answered | the bound the opening used, which doubles as it does | `sdk-session-welcome` | `Broken.NoWelcome`: `the node answered the Session and sent no Welcome within 2s` |
| a `Registered` or `RegisterFailed` for a `Register` that was written | the lease ttl the Welcome named, from the moment the first `Register` of the Session was written | `sdk-session-registered` | `Broken.NoRegistered`: `the node sent no Registered for the group g1 within the lease ttl of 30s` |

Both are the breaks of a Session the node left silent: the responder reconnects with the back-off of the sdk and the failure counts as one more in a row, exactly as `Silent` does. Neither ends the responder, because no other node is known to answer differently. A first frame that is not a Welcome, or a second Welcome, is a protocol violation and ends the responder, as in Rust.

An unreadable message ends the stream under it (the transport closes the call with `INTERNAL`), which the reader hands the actor as the end of the stream; `Broken.Rpc` with that status is what the responder reconnects after. A test reads a node that writes bytes that are no frame.

## Consequences

No wait of the responder is unbounded for something a node may never send. A node that is slow to register for longer than the lease it granted is left, which is the lease's own meaning. The extra waits appear in the `waits` report of the conformance clock under their own names; no scenario reads them, and none of the scenarios gives the node less than a lease ttl of silence before `Registered`.

What would change this: a node that legitimately registers slower than its lease ttl, which would be a spec change.
