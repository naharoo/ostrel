# 0254. `Accepted` carries the initial grant of `up`, so a caller can count its items against it

- Status: Accepted. Amends [0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md) (decision 5)
- Date: 2026-12-12

## Context

The sender of a streaming call must not send an item past the grant of `up`: a node never queues one and fails the stream `RESOURCE_EXHAUSTED` ([ADR 0246](0246-the-wire-credits-are-additive-the-grant-is-cumulative-and-the-node-that-grants-a-channel-keeps-the-total.md) decision 3), so the wait is the SDK's ([§16.4](../spec/16-streaming.md)). The initial grant of `up` is the policy's `window_items` and `window_bytes`, and the node's `Credits` to a caller are `granted − sent` counted from that window ([ADR 0249](0249-what-a-node-forwards-of-a-stream-is-one-pass-over-its-channels-and-a-caller-is-told-the-end-of-down-by-the-final-frame.md) decision 8). [ADR 0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md) decision 5 says that no frame carries the initial grant of `up` to the caller and that how the SDK learns it is M3f's; "a raw client counts it from the op's policy". An SDK has no access to the op's policy. Without the window a sender either sends nothing until the Responder grants beyond the window (which it never does before it has read an item: a deadlock at the first item) or sends blind and is failed.

## Decision

1. **`Accepted` carries the initial grant of `up`**: two new fields, `up_credits` (`uint32`, items) and `up_credit_bytes` (`uint64`, bytes), the policy's `window_items` and `window_bytes` the node granted `up` at admission, and 0 and 0 for a call with no `up` channel (a request-response, a request-stream) and for the `Accepted` of an attach. A new field is a compatible change within `ostrel.gateway.v1` ([§30.9](../spec/30-sdks-codegen.md)); an SDK that reads neither field sends nothing it was not granted, as before.
2. **The node fills them from the window it already holds** (`AdmittedCall.up_window`), which is what its own credit count starts from, so what the caller counts and what the node counts are the one value.
3. **The SDK's credit for `up` is `up_credits` items and `up_credit_bytes` bytes, less the header's first item** where the call carried one (one item and its length), then each `Credits` frame added. A sender that reads `up_credits` of 0 on a call that has an `up` sends nothing until a `Credits` frame arrives.

## Consequences

- The wire grows by two fields; the spec's `Accepted` and §23.2 item 3 name them in the same change, and the DEFERRED text of ADR 0248 decision 5 is closed by this decision.
- A raw client may keep counting from the policy; nothing it relies on changes.
- The node's behaviour is unchanged apart from two fields on a frame it already writes.

## Alternatives considered

- *A first `Credits` frame carrying the window.* The node counts what it told the client from the window, so the frame would have to be told as not part of that count; it changes the credit conversation of a stage that is built and tested, where a field on `Accepted` does not.
- *The SDK reads the window from the descriptor or the policy.* The policy is the node's, and a cluster policy can change it per op; the node's own number at admission is the only one that cannot differ.
