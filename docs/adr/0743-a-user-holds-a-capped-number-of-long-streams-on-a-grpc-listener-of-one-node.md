# 0743. A user holds a capped number of long streams on a gRPC listener of one node

- Status: Accepted. Amends [0590](0590-a-user-holds-a-capped-number-of-event-streams-per-node-and-a-request-body-has-a-time-bound-of-its-own.md)
- Date: 2026-12-18

## Context

The HTTP edge holds a user to `http.max_event_streams_per_user` event streams ([ADR 0590](0590-a-user-holds-a-capped-number-of-event-streams-per-node-and-a-request-body-has-a-time-bound-of-its-own.md)). A gRPC `Invoke` or `Attach` stream has only the `max_concurrent_streams_per_connection` times `max_connections` bound, so a holder of a user token can keep as many long streams as a listener has places, and a slow or idle authenticated caller costs the listener a place. The row of `DEFERRED.md` also named that the HTTP cap counts on one node and one listener, and that callers with no token of their own behind one proxy share the cap of the proxy's address.

## Decision

A gRPC listener holds a user to 64 open `Invoke` and `Attach` streams together. The user is the `subject` attribute its user token yields together with its `issuer`; a subject of another issuer is another user. The edge reads the user by verifying the token of the request's header as the admission verifies it, after the first frame is read and before the call is admitted, and refuses the RPC `RESOURCE_EXHAUSTED` ("the user holds N streams on this listener, the most it allows") where the user holds the cap: the call is never admitted, so a refused call cannot have run. A place is held until the conversation of the stream ends and is given back before the stream is seen to end. A user token the node refuses holds no place and is refused by the admission that follows, which counts it once (the edge's own reading counts nothing). A request with no user token is not counted.

Only users are counted, not clients, unlike the HTTP cap's fallback: a Client of the gRPC edge legitimately holds many concurrent calls, each a stream, and its bound is its quotas. The cap counts on one node and one listener and says so: a user holds the cap on each listener of each node, which is the shape of the HTTP cap. It is a constant of the composition root (`MAX_STREAMS_PER_USER`), not yet a configuration key: a key belongs to the listener's schema in `ostrel-config`, whose change is left to the package that owns that crate in M8.

The third part of the row, tokenless callers behind one proxy sharing the proxy address's cap, is a stance and not work. The HTTP cap counts a caller that sent no token by the address of its connection because nothing else tells it apart; behind a proxy that address is the proxy's, so those callers share one cap, which errs toward refusing and bounds the listener. A cap per forwarded address would trust a header the caller chooses unless the proxy is a trusted one, and a gRPC caller with no user token has no per-source cap at all, by the paragraph above. Neither edge counts a source more finely, and the operator who needs it puts the limit on the proxy.

## Consequences

A holder of a user token can no longer take every place of a gRPC listener. A user token's verification runs twice for an `Invoke` or an `Attach` that carries one (once for the cap, once in the admission), 24 to 52 microseconds each with the key set cached ([ADR 0647](0647-an-http-calls-tokens-are-verified-twice-and-stay-so.md)); a call with no user token pays nothing. A user who legitimately needs more than 64 concurrent calls through one user token needs the key that is not yet built.

## Alternatives considered

Counting the user after the admission, from the caller it returns: the call would already be admitted and could run. Reading the subject from the token unverified: any caller could exhaust another user's cap by naming them. Counting clients as the HTTP cap does: a client's concurrency is its quotas' business.
