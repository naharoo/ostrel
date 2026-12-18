# 0577. An admin inspects one payload of a call through a route open to every role, and every view is audited, shown or refused

- Status: Accepted
- Date: 2026-12-16

## Context

[§29.1](../spec/29-control-plane.md) lists `GET /calls/{id}/payload?part=request|result` for an admin and an op that is `inspectable`, audited as `payload.viewed`. [§27.5](../spec/27-payload-encryption.md) keeps a request only while its call is not terminal. The spec gives no answer shape, no status for a refusal and no word on what a refused view leaves in the audit log. `DEFERRED.md` held that the forwarded token comes back from `Backend::call` and that whoever built inspection must leave it out.

## Decision

- **The route is gated at `viewer`, and the role is a clearance.** The role gate answers a missing role with a bare `control.denied`. An operator who asks for a payload is making a refused view of one, so the handler passes the asker's role to the core as a `Clearance`, and the core judges it first, before it reads the call. The core also judges the op's `inspectable` in the call's own policy snapshot (the policy of its revision at admission) before it opens anything; a refusal opens no key.
- **The core reads the call through a type with no token.** `InspectableCall` is built by destructuring the whole record and has no field for the forwarded token, so no answer or error of an inspection can hold it.
- **What is shown `[SD]`.** `part=request` only while the call is not terminal; `part=result` is the response of a call that ended `OK` or, for a call that ended with a declared error, the error's payload with its type. Stream items are never shown, so the request of a call that carries none (`StreamRequest`, `Channel`) and the response of a streaming op are refused; a Broadcast has the results of its branches, not one, and is refused. A payload is shown as JSON by the revision the call ran under; a revision that is gone or does not tell it, a record that is not complete and an envelope that is not for its place are refused and never shown as bytes.
- **The answer `[SD]`.** `{"callId", "part", "type"?, "payload": <JSON>}`, `type` being the declared error's type. The payload is spliced in as the canonical JSON it already is.
- **The refusals `[SD]`.** 403: not an admin, the op not inspectable in the call's revision. 404: no such call, a malformed id. 409: the request of an ended call, the result of a running call, a result no longer kept, a call that ended with neither response nor declared error, a Broadcast, stream items, a payload its revision cannot tell. 503: a key the provider will not or cannot give, a Backend that could not be read (told without the Backend's own text). 400: a query that is not `part=request` or `part=result` alone.
- **The audit `[SD]`.** One `payload.viewed` per request, `accepted` when a payload was shown and `denied` for every refusal, malformed request and failed read, naming the target as the id the request gave, the `part` when the query named one, and the refusal's text as `detail`. A record never holds a payload.

## Consequences

An admin can read a payload only while the Backend and the key provider can serve it, and only where an operator marked the op `inspectable`. A viewer or operator learns nothing of a call's existence from this route beyond what the 403 of a call they may not inspect tells, and that refusal is on record. The Broadcast branch results and the shipped UI's reveal are left to a later stage; the Broadcast gap is recorded in `DEFERRED.md`.
