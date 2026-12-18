# 0630. A gap in a stream's channel ends the call interrupted with SEQ_GAP

- Status: Accepted. Amends [0249](0249-what-a-node-forwards-of-a-stream-is-one-pass-over-its-channels-and-a-caller-is-told-the-end-of-down-by-the-final-frame.md) and [0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md) in their `SEQ_GAP` limit
- Date: 2026-12-17

## Context

A reader that found a gap logged it and stopped forwarding; the stream waited for its idle timeout. The port now carries a detail code on a stream interruption (ADR 0618).

## Decision

A pass over the channels says whether it found a gap, on that pass and every later one. The caller's conversation (HTTP and gRPC) and the Responder's Session each ask the Backend once to end the call `STREAM_INTERRUPTED` with the detail code `SEQ_GAP`; the entries before the gap are forwarded first. A failed request is asked again at the next pass. A half-close numbered out of order stays refused as a violation of its client.

## Consequences

A stream whose entry a Backend lost ends at once instead of at its idle timeout.

## Amendment (2026-12-17)

The Responder side asks again as the caller side does: a request to interrupt the call for a gap that the Backend did not take is owed by the stream and asked again at each claim tick of the Session until it is taken. A stream that ended for the gap is no longer passed over, so the next pass of its channels is not where the request is repeated.
