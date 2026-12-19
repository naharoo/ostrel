# 0647. An HTTP call's tokens are verified twice, and stay so

- Status: Accepted. Amended by [0810](0810-the-user-token-of-an-http-call-is-verified-twice-as-the-client-token-is-and-its-share-of-a-call-is-not-measured.md)
- Date: 2026-12-18

## Context

The HTTP edge identifies the caller before it reads the content type and the body (ADR 0304), and the admission
identifies the same caller again from the same tokens, so each token of an HTTP call is verified twice. One
verification with the key set cached takes 24 to 52 microseconds (EdDSA 42, ES256 52, RS256 24). The stage asked for
the second to go if a measurement supported it.

## Decision

- **Not changed.** The change was built test first (the edge handing the caller it identified to the admission in
  the request, the admission taking it) and measured with the new `http` benchmark: 64 calls in flight over an HTTP
  Listener on Redis, the node's CPU per call from `/proc`, seven runs a side on a machine with nothing else running.
  Node CPU per call, median: 468 and 501.5 microseconds without the change (two series), 492 with it; calls a second
  1 599 and 1 543 without, 1 476 with. No difference. The comparison made earlier on a busy machine, which showed 15 %,
  was noise.
- The benchmark carries a client token only, which the node verifies with its own key and is the cheaper of the two;
  a call with a user token pays one more verification twice. At 24 to 52 microseconds against a call's 490 that is 5
  to 10 %, under the spread of the rig (a series spans 460 to 574 microseconds), so it cannot be shown here either.
- The edge keeps handing the admission the tokens, and the admission keeps reading them, so the admission never
  depends on what an edge says it verified.

## Consequences

- The `http` benchmark stays. A rig with a user-token issuer on the HTTP Listener would show the user token's share;
  the row of `DEFERRED.md` says so and keeps the cost.
- No ADR is amended.
