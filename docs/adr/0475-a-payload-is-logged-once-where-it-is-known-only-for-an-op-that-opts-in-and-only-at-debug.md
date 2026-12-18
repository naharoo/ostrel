# 0475. A payload is logged once, where it is known, only for an op that opts in and only at DEBUG

- Status: Accepted. Amended by [0484](0484-the-first-item-of-a-stream-is-no-request-payload-and-admission-writes-no-line-for-it.md), [0485](0485-a-payload-above-64-kib-on-the-wire-is-not-decoded-for-a-line-and-rendering-stops-at-the-cut.md), [0486](0486-the-result-payload-line-is-written-once-after-the-result-is-recorded-and-the-json-field-name-is-reserved-to-the-payload-log.md), [0574](0574-the-first-item-of-each-direction-of-a-stream-is-logged-from-its-plaintext-where-the-node-judges-it.md)
- Date: 2026-12-15

## Context

The log of a call may show its payloads as JSON, cut, for an op whose effective policy sets `log_payloads`,
and only at DEBUG. A payload crosses the node more than once: a caller sends it over either edge, a Responder
answers it, the caller reads it once or many times. Logging it where each edge sees it would write it twice for
one call and cost every edge its own decode.

## Decision

- The request is logged by the admission of a call that creates it, once, after the Backend admitted it (a
  duplicate that joined a call and a refused admission write none). The response, and the payload of a declared
  error, are logged where the node records the result of an attempt, once per attempt, from the bytes the
  Responder reported. Neither edge logs a payload.
- A line is written when the policy snapshot stored with the call has `log_payloads` **and** DEBUG is enabled
  for the line's target at that moment. The check comes first and the JSON decode is the body of a closure the
  logger runs only for a line it will write, so a node at INFO decodes nothing.
- The text is the canonical JSON of the message as the revision the call runs under declares it, cut to 4 KiB
  on a character boundary with a mark that says how long the whole was. A payload that does not decode is
  written as its size and the fact that it does not decode, never as its bytes.
- The line names its text `json`: the log writer redacts any field whose name ends in `payload` as a never-logged
  word, which is the rule that keeps a payload out of every other line.
- Only the payload is handed to the line: no token, no forwarded user token, no metadata value ever reaches it.
- The request line belongs to the call's span, the result lines to the span of their attempt ([ADR 0474]).
- The items of a stream are not logged: a line per item is too much, and the first item of each direction is
  not told apart from the others at the places that see them. `DEFERRED.md` carries the row.
- The plaintext is taken where the bytes are handed to `payload_log`: once payloads are encrypted at rest, the
  decryption is the one change at that argument, which M7 owns (`DEFERRED.md`).

## Consequences

- A call that ends before its Responder answers writes a request line and no result line.
- A result that breaks the contract is still written, as the Responder sent it, which is what the operator
  debugging it wants.
- The request line of a call admitted by the HTTP edge in JSON is written from the protobuf the admission made
  of it, so its JSON is the canonical form, not the caller's text.
