# 0710. A party waiting on a call reads its status, and the Redis admission stores the facts of it as fields

- Status: Accepted
- Date: 2026-12-18

## Context

A party waiting on a call re-reads the call every poll interval, and a wake of the call's channel reads it too. The read was `call`, the whole record: on Redis a script that returns the encoded request, forward and metadata (the `init` blob), every attempt and every branch. The poll keeps a few facts of it: the op, the tenant, the policy's dispatch, timeout and payload encryption, the state, the deadline, whether a cancel stands, the latest progress report, the outcome, the unicast branch's pending outcome, the decided outcome of a Broadcast with its branches, and how many attempts were made.

## Decision

- **`Backend::call_status(&CallId) -> Result<Option<CallStatus>>`.** `CallStatus` holds exactly those facts. `CallStatus::of_record` is its one definition (the projection of a `CallRecord`); the memory adapter answers with it, and the conformance rows F455 to F458 compare each adapter's answer with it at every state and assert the exact values of the facts that matter.
- **The Redis admission stores `timeout_ms` and `encrypt` as hash fields of the call** (layout change; Ostrel is live nowhere, so no migration). `call_status` is a script that reads only the fields it returns and sums the last dispatched attempt number of each branch, never decoding `init`. A call admitted by a node that stored neither field, as one in flight at an upgrade is, is answered `unprojected` by the script and the adapter reads its record and projects it with `CallStatus::of_record`: the layout version is not bumped, because a bump's migration rewrites the version alone and could not give those calls the fields, and F459 pins the fallback.
- **The attachments read the status.** `Attachments::read` (the poll) and the kind read of a joined caller use `Found::of_status`; `Found::of_record` is the status of the record, so the refusals of a record that describes no waitable call are unchanged. An attach and a look-up still read the record: they authorise by it and describe the call by it.
- **The result step of a Responder stays on `call`.** Its completion reads the policy snapshot, the contract identity and the trace, which are in `init`; the stopped-attempt check reads the branches' attempts. A second small method for either is not built; the DEFERRED row names what remains.

## Consequences

A Backend adapter gains one read method; every decorator and fake forwards it. A test or a scenario that held or counted the poll's `call` read holds or counts `call_status`. The Redis admission takes two arguments more.

## Alternatives considered

- A cut-down `CallRecord` with optional parts: every reader would handle absent parts, and the adapter would still decide which to leave out; a type of what a wait reads says it once.
- Reading the `init` blob and discarding it: the blob is what costs.
