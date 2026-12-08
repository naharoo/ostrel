# 0134. The wire changes of the reliability milestone are made once

- Status: Accepted. Amends [0079](0079-grpc-edge-for-responders.md), [0080](0080-rust-sdk-caller-runtime.md)
- Date: 2026-12-07

## Context

[§23.2](../spec/23-edge-grpc.md) and `proto/ostrel/gateway/v1/gateway.proto` are one text. The maintainer decided that the protocol of the reliability milestone moves in one stage, so that the node, the SDK and codegen are built against a wire that no later stage reopens, and settled five gaps. Several frames the stage names were already declared and only unused: `Accepted.attached`, the `branch` and `progress` frames of `InvokeServerFrame`, `AppError.retryable` and `message`, `Invocation.request_type` and `response_type`, the key selector of `CancelRequest`, and `CancelInvocation`.

## Decision

Every change is additive, apart from one removal; no existing field is renumbered or retyped.

- `Invocation.reg_id = 23` names the registration an attempt was claimed through. One Session may serve one op in two registrations, and a responder can answer a frame it cannot read.
- `Accepted.keepalive_interval = 9` (a `Duration`) is the `invoke_keepalive_interval` of the admitting node. Unset, a caller uses its SDK default. This amends [0080](0080-rust-sdk-caller-runtime.md), where the SDK takes the default as the interval because a caller cannot read a node's configuration: a caller now reads the interval from `Accepted`.
- A `Moved` before `Accepted` is a break before acceptance. [§6.5](../spec/06-deployment-runtime.md), [§17.4](../spec/17-cancellation-detach-attach.md) and [§30.4](../spec/30-sdks-codegen.md) say so: a call with an idempotency key is resubmitted with the same key and a call without one is never resubmitted. This corrects the three texts against each other and changes no frame.
- `Heartbeat.regs` and the message `RegCredits` (with `free_credits`) are removed: [§18](../spec/18-responders.md) gives them no meaning, and neither the node nor the SDK read or wrote them. `Heartbeat` reserves field number `2` and the name `regs`. This amends [0079](0079-grpc-edge-for-responders.md), which says `Heartbeat.regs` is not applied: the field no longer exists.
- `expires_in` is required of a token response. The node always sends it and the SDK already refuses a response without it; [§30.3](../spec/30-sdks-codegen.md) says so.
- `Accepted.attached`, the `branch` and `progress` frames to a caller, `AppError.retryable` and `message`, `Invocation.request_type` and `response_type`, the key selector of `CancelRequest` and `CancelInvocation` stay as declared. Their documentation in the proto and [§23.3](../spec/23-edge-grpc.md) now says what they mean. `Invocation.initial_credits` and `stream` stay unset until streams are built.
- `Drained` is the one new frame: [ADR 0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md). The answer to a cancel by key is decided in [ADR 0136](0136-a-not_found-of-a-cancel-by-key-does-not-say-that-the-call-has-ended.md).
- Capabilities: `branch` frames are gated by `broadcast`, `progress` frames by `progress` and a cancel by key by `cancel_by_key`, all of [§30.9](../spec/30-sdks-codegen.md). `drain_ack` is new.

## Consequences

A peer that predates a field skips it as an unknown field, and a node sends a new frame only where the peer listed its capability. An old SDK that still sent `regs` is read as if it sent none, which loses nothing because nothing read them. The node and the SDK start to send and read the new fields in later changes; until then they stay unset.
