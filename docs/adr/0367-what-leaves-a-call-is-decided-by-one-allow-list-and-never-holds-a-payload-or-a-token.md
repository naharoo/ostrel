# 0367. What leaves a call is decided by one allow-list and never holds a payload or a token

- Status: Accepted
- Date: 2026-12-14

## Context

A call record holds the forwarded user token and will hold payloads; an outcome carries the payload and the message of an error a Responder reported. An Admin API that serialised a record by derive would leak every field added to it.

## Decision

One module serialises a call. It destructures each type it reads, `CallSummary`, `Outcome` and `AppError`, naming every field and without a `..`, so that a field added to a type does not compile until it is serialised or deliberately left out, with a `_` that says so. The summary shows the call's identifiers, op, state, times, tenant, scope and client, and its outcome's code, executed, reject reason, detail, detail code and attempts. Of an error a Responder reported it shows the type and whether it can be retried, and not the payload or the message, which are the Responder's own data and text. The retry-after and the call id of an outcome are left out as redundant. The forwarded user token is on the call record alone, which no route reads yet, and the route that does will go through the same module.

## Consequences

Adding a field to an outcome or a summary is a compile error in `ostrel-control`, which is the test that fails, and the tests plant a payload and a message under an error and find neither in the response. The cost is that an operator reads no error message in a listing; the full record, when built, decides whether it shows them.
