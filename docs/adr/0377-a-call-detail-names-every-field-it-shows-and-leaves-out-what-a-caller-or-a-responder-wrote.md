# 0377. A call detail names every field it shows and leaves out what a caller or a Responder wrote

- Status: Accepted. Amended by [0397](0397-a-call-detail-shows-the-cancel-reason-the-idempotency-key-and-the-labels.md)
- Date: 2026-12-14

## Context

`GET /calls/{id}` answers the full record of a call: its attempts timeline, branches, progress and outcome. A call record holds the forwarded user token (until the call ends), the request, forward and metadata bytes, the text and payload of a Responder's error, a progress message, and the payload of each Broadcast branch result. [ADR 0367](0367-what-leaves-a-call-is-decided-by-one-allow-list-and-never-holds-a-payload-or-a-token.md) fixed one allow-list for what leaves a call; the milestone's decision on the Admin API reading a call says the forwarded token never leaves and nor does a payload.

## Decision

`call_detail.rs` destructures `CallRecord`, its `CallRecordInit`, every `BranchRecord`, every `AttemptRecord` and each of the small records by name, with no `..`, so a field added to any of them does not compile until it is shown or deliberately left out. Left out: the forwarded token, the request, forward and metadata bytes, the `PolicySnapshot` (the effective policy is read from `/ops/{op}`), the dedup hashes, the Session id of an attempt, the tracestate and baggage, a progress message, a branch result's payload, and (through the shared outcome body) an error's payload and message. Shown: identity, revision, state, times, the cancel mark, the collect rule, progress percent and time, the decided outcome with each branch's outcome, every branch with its dispatched span ids and attempts, and each attempt's group, registration, client, node, labels, lease, stopping mark, outcome and span id.

An unknown id and an id that does not parse are the same 404 problem with the same detail, and a malformed id reaches no read, so the route tells nothing about which ids are well formed.

## Consequences

An operator can follow a call without any text a caller or a Responder wrote. The Session id is an opaque id the node chose; it stays out because nothing an operator needs depends on it. Each planted value (token, payloads, messages, tracestate, baggage, Session id) is searched for in the whole body by a test.
