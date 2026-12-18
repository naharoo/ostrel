# 0484. The first item of a stream is no request payload and admission writes no line for it

- Status: Accepted. Amends [0475](0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md). Amended by [0574](0574-the-first-item-of-each-direction-of-a-stream-is-logged-from-its-plaintext-where-the-node-judges-it.md)
- Date: 2026-12-15

## Context

[0475](0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md) says the
items of a stream are not logged. For a client-streaming op and a Channel the payload an admission carries is item 1 of
the `up` direction, not a request: the call keeps no request. The admission logged it under "the request payload of a
call", so a line showed an item, against the ADR, the spec sentence and the `DEFERRED.md` row.

## Decision

- Admission writes no payload line for an op whose request is a stream (`StreamRequest`, `Channel`).
- For an op that streams only its response (`RequestStream`) the request is a unary request and is written; no item of
  its response is.
- Each exchange pattern has a test.

## Consequences

- No line shows any item of any stream, in either direction, under `log_payloads`.
- A client-streaming or Channel op's first item has no line at all until items are logged (`DEFERRED.md`).
