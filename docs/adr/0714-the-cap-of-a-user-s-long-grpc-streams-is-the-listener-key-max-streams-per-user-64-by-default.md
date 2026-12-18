# 0714. The cap of a user's long gRPC streams is the listener key max_streams_per_user, 64 by default

- Status: Accepted. Amends [0743](0743-a-user-holds-a-capped-number-of-long-streams-on-a-grpc-listener-of-one-node.md)
- Date: 2026-12-19

## Context

[ADR 0743](0743-a-user-holds-a-capped-number-of-long-streams-on-a-grpc-listener-of-one-node.md) capped the `Invoke` and `Attach` streams one user holds on a gRPC listener of one node at 64, a constant of the composition root, and left the key to the package that owns `ostrel-config`. The configuration spec names no key for it, so the name is a choice; a user who needs more than 64 concurrent calls through one user token had no way to raise it.

## Decision

- A listener has `max_streams_per_user`, an integer, default 64, beside `max_concurrent_streams_per_connection`: the streams of the kind the cap counts are per listener like that bound, and a key of the listener itself, not of the `http` block, because an `http` listener has its own (`http.max_event_streams_per_user`). A `http` listener ignores it, as it ignores `max_message_bytes`.
- Config check refuses 0 (`NotPositive`, at `listeners[i].max_streams_per_user`): a listener that lets no user hold a stream serves no call.
- The node gives each gRPC listener `UserStreams` of its own listener's value (`grpc_edge::user_streams`); the constant is gone. The default of 64 keeps the behaviour of ADR 0743.
- The line is in the configuration spec, `[SD]`.

## Consequences

The cap of 0743 is configurable per listener, and the part of its Consequences that said a user needing more than 64 had no way is closed.
