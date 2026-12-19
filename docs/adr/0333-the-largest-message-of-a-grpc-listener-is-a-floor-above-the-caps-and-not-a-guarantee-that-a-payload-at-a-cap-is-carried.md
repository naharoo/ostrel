# 0333. The largest message of a grpc listener is a floor above the caps, not a guarantee that a payload at a cap is carried

- Status: Accepted. Amends [0326](0326-the-largest-message-of-a-grpc-listener-holds-the-larger-cap-and-its-framing.md). Amended by [0625](0625-a-broadcast-final-over-the-largest-message-ends-responder-failed-payload-too-large.md); [0628](0628-the-sdk-decodes-messages-up-to-a-limit-the-client-sets-32-mib-by-default.md), [0629](0629-the-names-of-an-op-are-bounded-at-contract-time-so-the-floor-of-a-listeners-message-can-count-them.md); amended by [0716](0716-the-fields-a-frame-carries-beside-a-payload-have-bounds-and-the-floor-of-a-listener-s-message-counts-them.md)
- Date: 2026-12-14

## Context

[ADR 0326](0326-the-largest-message-of-a-grpc-listener-holds-the-larger-cap-and-its-framing.md) restored the
spec's `(≥ caps + framing)` and wrote into [§23.3](../spec/23-edge-grpc.md) that the check exists "so that a
payload at a cap is never refused by the transport". No check on one number can deliver that:

- Every frame that carries a payload also carries envelope fields the protocol requires: `CallHeader.op`;
  `Invocation`'s ref, op, revision, deadline, type names and registration id; `Result.ref`; `Final.outcome`. Op
  names and identifiers arrive at runtime, so the envelope is unbounded statically and no fixed allowance
  covers it. A limit of exactly the cap plus the framing refuses a payload at the cap on all four paths.
- A Broadcast `Final` holds one payload per branch, each three length-delimited levels deep (`final`,
  `branches`, `payload`). Two branches that answer at the cap can never fit under a limit tied to one cap. A
  single branch fits only because the transport library leaves the 5-byte prefix out of its count.

Redesigning the framing (chunking branches across frames) is a protocol change and a product decision.

## Decision

The config check of a `grpc` listener is a floor and says so: `max_message_bytes` must be at least the larger
of `caps.max_request_bytes` and `caps.max_response_bytes` plus `MESSAGE_FRAMING_BYTES` (17, unchanged). It
catches a limit at or below a cap and nothing subtler.

The spec no longer says a payload at a cap is never refused. It says the limit must also leave room for the
envelope of the frame, and on a Broadcast for every branch together, that a limit near the floor can refuse
payloads at a cap, and that the default of 32 MiB against 16 MiB caps leaves that room in practice.

`MESSAGE_FRAMING_BYTES` is private to `ostrel-config`: nothing outside it used the export. The tests state the
floor as the number 17 and not through the constant, so changing the allowance fails a test.

A Broadcast `Final` whose branches together exceed `max_message_bytes` fails at the transport; that is a row in
`docs/DEFERRED.md` for the maintainer to decide.

## Consequences

- The spec states only what the check delivers; the sentence of ADR 0326 about the guarantee is withdrawn, and
  its derivation of the constant stands.
- An operator who sets the limit near the floor is told by the spec that it may refuse at-cap payloads.
- The multi-branch limit stays open until the maintainer decides on chunking or a per-branch bound.
