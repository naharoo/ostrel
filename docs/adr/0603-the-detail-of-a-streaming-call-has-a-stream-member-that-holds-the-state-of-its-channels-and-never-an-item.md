# 0603. The detail of a streaming call has a `stream` member that holds the state of its channels and never an item

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 44 has the streaming call page show each channel's last sequence, bytes, grant and close, read through the Backend's `stream_state`.

## Decision

`GET /calls/{id}` of a call whose pattern is `REQUEST_STREAM`, `STREAM_REQUEST` or `CHANNEL` carries `stream: {up?, down?}`, each channel `{lastSeq, bytesSent, grantedSeq, grantedBytes, halfClosed}`; a request-stream call has only `down`, a stream-request only `up`. `ostrel_core::stream_view` reads it, and reads nothing for a pattern that is not a stream. The member is absent for a unary call and for a streaming call the Backend holds no channel state for, and a failed channel read is the route's problem. No type holds an item, so none can reach a page.

## Consequences

A streaming call's page costs one Backend read per channel. `bytesSent` is what the channel's accounting holds (`cum_bytes`), not what crossed a network.

## Amendment (round F1)

A streaming call's detail also names `idleTimeoutUs`, the idle timeout of its policy snapshot (absent where the policy sets none), which the call page shows with the channels.
