# 0628. The SDK decodes messages up to a limit the client sets, 32 MiB by default

- Status: Accepted. Amends [0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md)
- Date: 2026-12-17

## Context

Nothing in `ostrel-sdk` set `max_decoding_message_size`, so a message the SDK received was refused above tonic's 4 MiB while a node carries payloads of 16 MiB under a `max_message_bytes` of 32 MiB.

## Decision

Every stub of the Gateway service the SDK makes decodes up to `Bounds::max_decoding_message_bytes`, 32 MiB by default (the node's own default). A test on a real connection decodes a 5 MiB response under the default and refuses a message over the setting `OUT_OF_RANGE`.

## Consequences

A client of a node whose `max_message_bytes` is larger sets its own.
