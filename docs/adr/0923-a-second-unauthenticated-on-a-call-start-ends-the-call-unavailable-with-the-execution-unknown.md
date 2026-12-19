# 0923. A second UNAUTHENTICATED on a call start ends the call UNAVAILABLE with the execution unknown

- Status: Accepted
- Date: 2026-12-19

## Context

The SDK specification says to refresh the token once and retry the RPC start once on `UNAUTHENTICATED`. It is silent
on what a caller sees when the retry is refused the same way. ADR 0080 maps only "the caller has no access token"
to `REJECTED/UNAUTHENTICATED` with `executed: NO`; a status the node answered is a failed RPC start, which the
SDK reports as an interruption before Accepted. The conformance scenario summary said "a rejection" while its
assertion said `UNAVAILABLE`.

## Decision

- A second `UNAUTHENTICATED` on a call start ends the call `UNAVAILABLE` with `executed: UNKNOWN`: the token is not
  renewed again, the start is not retried, and no resubmission follows. The scenario summary now says so.
- `REJECTED/UNAUTHENTICATED/NO` stays for the one case the SDK itself knows nothing was sent: it holds no token.

## Consequences

- `UNKNOWN` never claims more than the SDK knows; it is the choice that cannot weaken a delivery guarantee.
- A port that reports `REJECTED/UNAUTHENTICATED` for the repeated status fails the scenario, on purpose.

## Alternatives considered

- `REJECTED/UNAUTHENTICATED/NO`: truthful for a node that authenticates before reading any frame, but the SDK
  cannot tell that node from a proxy in front of it, so it would claim a certainty it lacks.
