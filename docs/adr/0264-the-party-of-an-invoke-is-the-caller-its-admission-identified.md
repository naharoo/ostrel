# 0264. The party of an `Invoke` is the caller its admission identified

- Status: Accepted. Amends [0266](0266-the-gateway-judges-a-caller-with-no-client-token-when-it-reads-the-call-header-and-a-session-always-needs-a-client-token.md) (decision 3)
- Date: 2026-12-13

## Context

[0266](0266-the-gateway-judges-a-caller-with-no-client-token-when-it-reads-the-call-header-and-a-session-always-needs-a-client-token.md) decision 3 had the gateway build the party of an `Invoke` after admission by verifying the user token a second time, and answered a party that could not be built with a `Final` frame carrying `REJECTED`. That cannot hold. By then the call is written to the Backend, may be dispatched, holds a dedup record if it has a key and is counted against its quotas, while [§12](../spec/12-outcomes.md) defines `REJECTED` as "no call created": the caller gets an empty `call_id`, cannot cancel or attach, and a caller with no idempotency key reads it as "nothing happened" and sends the call again, which then runs twice. A streaming call on that path is never cancelled either, because the cancel for a caller that left lives in the conversation of an accepted call, which that branch never reaches. The second read is also not free: it runs at a later instant against a key set that may have expired, so a fetch can sit between the write and `Accepted`, and it runs for every `Invoke` that names a user, on private listeners too. Decision 3 said the admitted call "finishes as any call whose caller left", which is false for client-streaming and bidi calls.

Decision 2 of 0266 also changed what a Session on a public listener does: before it, the edge refused every Session there, including one with a valid client token; now a Session with a valid client token is accepted, and one without a client token is refused. That is a behaviour change.

## Decision

1. **Admission hands out the caller it identified.** The admission of a call answers the call it admitted together with the `Caller` (client, user, tenant) it identified; the gateway acts for that caller. The token is verified once.
2. **A call that is written is never answered `REJECTED`.** Nothing between the write and `Accepted` reads a token or can refuse the call, so the party exists whenever the call does.

## Consequences

- The failure mode, the extra fetch between the write and `Accepted`, and the reach over private listeners are gone.
- The `Caller` is built at one instant, the one admission read the tokens at; a user token that expires while a long call runs affects nothing, as for any call.
- `Attach`, `GetCall` and `Cancel` still build their party from the request, as they have no admission.

## Alternatives considered

- **Keep the second read and send `Accepted` when it fails.** It would end the call through the normal path, but it keeps the second verification and the fetch between the write and `Accepted`.
- **Carry the party in the admitted call.** 0266 declined it because `AdmittedCall` is built in many fixtures; a pair returned by the admission leaves that type as it is.
