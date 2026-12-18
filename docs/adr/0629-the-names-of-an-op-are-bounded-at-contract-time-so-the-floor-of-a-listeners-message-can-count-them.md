# 0629. The names of an op are bounded at contract time, so the floor of a listener's message can count them

- Status: Accepted. Amends [0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md)
- Date: 2026-12-17

## Context

[ADR 0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md) said no fixed allowance covers a frame's envelope because op names and type names arrive at runtime. The orchestrator decided they are bounded when the contract is pushed. No limit in the proto ecosystem helps: `protoc` and `buf` bound no identifier's length, and the practical ceiling is the HTTP/2 header size (16 KiB for the `:path` of an rpc), far above what a frame should carry.

## Decision

- **`OP_NAMES_TOO_LONG`** (error): the full names of the op, its request, its response and each declared error, summed, are at most `MAX_OP_NAMES_BYTES` = 2048 bytes. A declared error that does not resolve counts as written. A contract at 2048 is accepted and at 2049 refused, with the total and the bound in the message.
- **The floor.** The config check of a `grpc` listener keeps `max_message_bytes` at least the larger cap plus 17 bytes of framing, 286 of a sealed payload's envelope (3 + a 255-byte DEK id + 12 + 16, pinned by a test of the crypto crate) and 2048 of names, 2351 in all. The 286 is deliberate headroom and not a counted field: a payload is opened before a frame is written, so no gRPC frame carries a sealed envelope. What no rule bounds is uncounted: custom metadata, the forwarded user token, the identities of the caller and the user (ids, labels, typed attributes), the trace context, the idempotency key, the tenant, the ids, the timestamps and the stream limits (amended 2026-12-17). The default of 32 MiB against 16 MiB caps is unchanged.
- **Not counted**, and said in §23.3: the custom metadata of a call and the user token it forwards, which no rule bounds. `DEFERRED.md` keeps the row for them.

## Consequences

A contract with names near the bound is refused where it was accepted. 2048 leaves about 650 bytes for each of four names, which no contract in the repository approaches.
