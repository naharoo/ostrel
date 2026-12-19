# 0810. The user token of an HTTP call is verified twice, as the client token is, and its share of a call is not measured

- Status: Accepted. Amends [0647](0647-an-http-calls-tokens-are-verified-twice-and-stay-so.md) in what it left open
- Date: 2026-12-19

## Context

The HTTP edge identifies the caller before it reads the body, and the admission identifies the same tokens again
([ADR 0304](0304-a-caller-is-identified-before-the-content-type-and-the-text-of-a-credential-refusal-is-the-carriers.md)),
so each token of an HTTP call is verified twice. [ADR 0647](0647-an-http-calls-tokens-are-verified-twice-and-stay-so.md)
built the edge handing its identified caller to the admission, measured it with a client token (no difference in node
CPU per call: about 490 microseconds, a series spanning 460 to 574) and kept the two verifications. It left the user
token's share open: one verification with the key set cached takes 24 to 52 microseconds
([`benchmarks/m7.md`](../benchmarks/m7.md): EdDSA 42.2, ES256 51.9, RS256 23.9), so dropping the second verification
of a user token would save 5 to 10 % of a call, under the spread of the rig, whose HTTP Listener has no user-token
issuer. M8 built no such rig, and its benchmarks (`benchmarks/m8.md`) carry no user token either.

## Decision

- A user token of an HTTP call is verified by the edge and again by the admission, as a client token is, and that
  stays. The reason is ADR 0647's: the admission never depends on what an edge says it verified.
- The user token's share is not measured, and the decision does not wait for it: the most the change could save is
  one signature check of 24 to 52 microseconds with the key set cached, a bound taken from the measured cost of one
  verification and not from a measured call.
- The row of `DEFERRED.md` is deleted. A rig with a user-token issuer on the HTTP Listener that shows the share above
  the spread is what would reopen it, by a new ADR.

## Consequences

An HTTP call that carries a user token pays one more signature check than a call that would trust its edge. Nothing
in the code changes.
