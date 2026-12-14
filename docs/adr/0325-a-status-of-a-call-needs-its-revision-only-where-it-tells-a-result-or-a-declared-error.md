# 0325. A status of a call needs its revision only where it tells a result or a declared error

- Status: Accepted. Amends [0317](0317-a-result-the-node-cannot-tell-is-internal-and-never-a-result-left-out.md)
- Date: 2026-12-14

## Context

[ADR 0317](0317-a-result-the-node-cannot-tell-is-internal-and-never-a-result-left-out.md) answered `500 INTERNAL`
on every read and every cancel of a call whose revision cannot be read, a call still going on, a protobuf read
and a cancel that had already taken effect included. [ADR 0293](0293-the-result-of-a-call-resource-is-decoded-and-a-found-call-is-always-http-200.md)
and [§24.4](../spec/24-edge-http.md) say the status of `GET /v1/calls/{call_id}` is `200` whenever the call
resource exists, and gRPC `GetCall` reads no revision at all. A revision that cannot be read was therefore
answered `500` over HTTP where gRPC answered, for a call with nothing to decode, and a caller whose cancel
succeeded was told the request failed. Admission already treats an unreadable revision as "not deprecated".

## Decision

1. **A status is `200` whenever nothing in its answer is decoded:** the protobuf form, always; a call still going
   on; a call that ended with no result, no declared error and no branch that has either; a cancel whose
   status is any of these. A cancel that took effect is never told as a failure for this reason.
2. **`Deprecation` is a warning, and an unreadable revision tells none.** The status is answered without it.
   The node logs the reason.
3. **`500 INTERNAL` stays in one case only:** the JSON form of a status that holds a result, a declared error
   or a branch with either, when the revision the call ran under cannot tell it. There is no honest document to
   return, and a `200` without the result would read as a call that produced none. The problem keeps what the
   call did ([ADR 0317](0317-a-result-the-node-cannot-tell-is-internal-and-never-a-result-left-out.md)).
   A cancel that finds a call that already ended with such a result is a read of it and answers the same.

## Consequences

- HTTP and gRPC answer alike wherever no decode is needed, and a revision the Backend forgot no longer makes a
  running call unreadable.
- ADR 0317's consequence "a status read of a call still going on is `500` too" no longer holds; the rest of
  ADR 0317 stands.
