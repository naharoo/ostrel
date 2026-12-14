# 0326. The largest message of a grpc listener holds the larger cap and its framing

- Status: Accepted; amended by [0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md). Amends [0321](0321-a-listener-names-its-largest-message-and-the-config-check-keeps-it-above-the-caps.md)
- Date: 2026-12-14

## Context

[§23.3](../spec/23-edge-grpc.md) says the maximum message size is a listener default of 32 MiB `[SD]`
`(≥ caps + framing)`. The `[SD]` marks the default; the constraint exists so that a payload at the documented cap
always fits. [ADR 0321](0321-a-listener-names-its-largest-message-and-the-config-check-keeps-it-above-the-caps.md)
rewrote the constraint to "at least the larger cap" to match the check it described, and recorded that a payload
at the cap may then be refused `OUT_OF_RANGE`. That weakened a delivery guarantee to fit the code.

## Decision

The spec sentence is restored. The config check of a `grpc` listener requires
`max_message_bytes >= max(caps.max_request_bytes, caps.max_response_bytes) + MESSAGE_FRAMING_BYTES`, and a
violation names that sum as the least.

`MESSAGE_FRAMING_BYTES` is 17, derived as: 5 bytes of gRPC framing before every message (a flag byte and a
four-byte length; the transport library counts a message without them, so the allowance is conservative by
that much), plus two nested length-delimited fields, the member of the frame that holds the payload's message
and the payload field itself, each a one-byte tag (every field number involved is below 16) and a length of at
most five bytes (a protobuf length is below 2^32).

The key applies to the `grpc` kind alone and is not checked on an `http` listener, which limits a body by
`http.max_body_bytes`: an HTTP-only config no longer has to set a key that does nothing.

## Consequences

- The fixed overhead of framing is covered, so a payload at a cap is not refused for it. The other fields of
  the message that carries a payload (the op, keys, identifiers) are content of the call, not framing, and the
  default of 32 MiB against 16 MiB caps leaves room for them; an operator who sets the key to exactly the sum
  has no room for them.
- A config that raised a cap to the key's value is now refused until the key is raised with it.
- Nothing bounds `caps.max_request_bytes` and `caps.max_response_bytes` from above except this check on `grpc`
  listeners; a config with no `grpc` listener has none.
