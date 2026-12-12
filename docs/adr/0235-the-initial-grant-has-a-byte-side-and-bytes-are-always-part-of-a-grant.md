# 0235. The initial grant has a byte side, and bytes are always part of a grant

- Status: Accepted. Amends [0079](0079-grpc-edge-for-responders.md)
- Date: 2026-12-12

## Context

A grant is items and bytes ([§16.4](../spec/16-streaming.md)), but the two places that carry the initial grant of the channel a caller reads, `CallHeader.initial_credits` and `Invocation.initial_credits`, carry items only, and [§30.9](../spec/30-sdks-codegen.md) lists a capability, `stream_bytes_credits`, that would have let a party opt in to the bytes. M3 decision 8 makes bytes part of every grant.

## Decision

**`CallHeader` and `Invocation` each gain a `uint64 initial_credit_bytes`** (`CallHeader` field 15, `Invocation` field 25, the next free number of each), beside `initial_credits`. Both fields are the initial grant of responder → caller items (`down`).

**`0` is the policy's value and a larger value is capped by it.** `initial_credits` 0 is the policy's `window_items` and `initial_credit_bytes` 0 is its `window_bytes`; a value above either is lowered to it, never refused, because a caller states what it can hold and the policy states what the node will let be held. The node writes the capped values into the `Invocation` it sends the responder. The initial grant of `up` is the policy's window; no frame carries it.

**The capability `stream_bytes_credits` is deleted** from the v1 list of [§30.9](../spec/30-sdks-codegen.md). Nothing is negotiated: a field an old peer does not know reads as 0, which is the policy window, and a peer that sends it to a node that does not read it loses nothing but the lowering. [ADR 0079](0079-grpc-edge-for-responders.md) names the capability among the features of later milestones; it is amended, and its text stays as it was written.

## Consequences

- The fields sit unread on the wire until M3e; a node of this work package refuses streaming calls before it reads them.
- The caps `max_stream_window_items` and `max_stream_window_bytes` already bound the windows, so the lowering never needs a cap of its own.

## Alternatives considered

**Keeping the capability and gating the byte field on it.** Rejected: bytes being part of the grant is a rule of the credit model, not an optional feature, and a gate on it would leave two grant models to test.

**Refusing a value above the window.** Rejected: an SDK that mirrors its own buffer size would fail a call that a node can serve with the window it has.
