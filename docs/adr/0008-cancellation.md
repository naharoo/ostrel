# 0008. Cancellation

- Status: Accepted. Amended by [0034](0034-stream-caller-disconnect-cancels.md) (L67, streams only); L68 extended by [0038](0038-attach-and-cancel-by-creating-client.md)
- Date: 2026-12-03

## Context

Callers, operators and Ostrel itself (on deadlines) need to stop Calls that may be running on another Node. This decision defines the cancel API, its idempotency, authorisation, how a cancel reaches the Responder, and how detaching differs from cancelling. These items come from the former ledger section "Cancel".

## Decision

- **L65.** Explicit cancel operation: gRPC `Cancel(call_id)`, HTTP `POST /v1/calls/{call_id}:cancel`, cancel by `(op, idempotency_key)`, bulk cancel in Control plane.
- **L66.** Cancel is idempotent (finished call → returns final outcome). Cancel before dispatch is guaranteed (executed NO).
- **L67.** Detach (or dropping connection) = stop waiting only; explicit cancel stops call for everyone attached.
- **L68.** `authz.cancel` CEL rule per op; default same dedup scope as original call; Control-plane operators can always cancel.
- **L69.** Cancel carries `reason` passed to responder, audit log, trace.
- **L70.** Cancel addressed to the call through the backend (CANCEL_REQUESTED in call record); fast path notify node holding responder connection; guaranteed path via heartbeat acks carrying call state; every node runs a deadline reaper claiming expired call records atomically.

## Consequences

- Cancel state lives in the call record, so a cancel works regardless of which Node the Caller and Responder are connected to.
- Notifications only speed cancellation up; correctness relies on heartbeat acks and reapers, so worst-case cancel latency is bounded by the heartbeat interval.
- Responders may ignore a cancel; Ostrel then reports `executed: UNKNOWN` and holds the dedup record as described in L33.
- For unary calls, a disconnecting Caller does not stop work, which enables re-attach but means abandoned calls run to completion or deadline.
