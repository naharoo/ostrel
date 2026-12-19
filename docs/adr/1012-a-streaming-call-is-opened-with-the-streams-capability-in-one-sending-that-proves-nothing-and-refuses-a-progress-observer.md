# 1012. A streaming call is opened with the `streams` capability in one sending that proves nothing, and refuses a progress observer

- Status: Accepted
- Date: 2026-12-19

## Context

Spec §30 lists `streams` for the `Invoke` of a streaming call and no `progress`, and a stream that carries a progress frame is a protocol violation. The Rust SDK opens a streaming call once, with no resubmission and no second sending on a connection of its own, and answers every refusal of the rpc as a break before acceptance with the execution unknown. The unary `Invoke` proves a request never written (a connection that cannot be made twice, a `REFUSED_STREAM`) and answers the execution `NO`. A node may answer the headers, the `Accepted` frame and a failing status in one batch of frames; a reader that takes the status first reports an accepted call as never accepted.

## Decision

- A streaming call lists only `streams`, sends its header once and is bound by the attempt bound (or the call's timeout where that is shorter) while waiting for a node to answer; the Rust SDK has no bound there, which can leave a call waiting for a node that accepted the connection and never answered. A refusal, a connection that cannot be made, or no answer ends the call as a break before acceptance with the execution unknown; only a missing token (`REJECTED/UNAUTHENTICATED`) and an argument the SDK refuses (`REJECTED/INVALID_ARGUMENT`) are `NO`, because nothing was sent. Only the unary `Invoke`, and a broadcast, which follows it, may prove a request never written.
- The SDK refuses before writing anything, with `REJECTED/INVALID_ARGUMENT` and the execution `NO`, every refusal of a unary call that applies (a key field that is empty, a key the op does not take, a user token, a timeout, a target group, a metadata name) and, for the three streaming shapes, a progress observer, which no frame of a streaming call reports to.
- The frames of the stream are read in order and the status is read after them: a call whose accepted frame came with a failing status in the same batch is accepted, and ends interrupted.

## Consequences

A caller never reads `executed: no` from a streaming call that was written, and never loses an accepted call to the order of what arrived in one batch.

## Alternatives considered

An unbounded wait for the first answer, as Rust has, was rejected as a way to hang a caller on a node that never answers; the bound only turns the hang into an interruption with the execution unknown, which is the weakest claim.
