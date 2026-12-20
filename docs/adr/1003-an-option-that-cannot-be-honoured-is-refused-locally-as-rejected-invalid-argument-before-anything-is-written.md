# 1003. An option that cannot be honoured is refused locally as REJECTED with INVALID_ARGUMENT, before anything is written

- Status: Accepted
- Date: 2026-12-19

## Context

A call option the op cannot honour (a key on an op that never reads one, a group for an op that does not target a group) would be dropped silently, or reach the gateway to be refused after a call id was spent. Either lets a caller believe something that is not so.

## Decision

`prepareCall` refuses, with outcome `REJECTED`, reason `INVALID_ARGUMENT` and `executed: no`, before anything is written to a node:

- an idempotency key on an op whose `keying` is neither `header` nor `generated`;
- an idempotency key that is named but empty;
- a `targetGroup` on an op that does not declare `targetsGroup`;
- a call timeout that is not longer than no time at all, or too long to travel as a protobuf duration;
- an attach by something that is not a call id.

The refusal is a result of the call (`ok: false`), or a thrown `OstrelCallError` where `throwOnError` is set, exactly as a refusal by the gateway would be. Each refusal has a test asserting the exact failure.

## Consequences

A caller cannot pass an option the runtime would ignore. The refusals are the runtime's own: they are listed in the conformance vocabulary only where the Rust SDK also refuses.
