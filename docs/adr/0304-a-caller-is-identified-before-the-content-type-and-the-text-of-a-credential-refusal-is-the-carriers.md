# 0304. A caller is identified before the content type is read, and the text of a credential refusal is the carrier's

- Status: Accepted; amended by [0311](0311-a-credential-header-the-caller-got-wrong-refuses-the-request-on-every-route.md) and [0647](0647-the-http-edge-hands-the-caller-it-identified-to-the-admission.md)
- Date: 2026-12-13

## Context

[§24.2](../spec/24-edge-http.md) says a request with no token is `401` whatever its content type, and the natural order of a handler is the opposite. The two bearer refusals moved into the core by [ADR 0301](0301-a-caller-is-identified-in-ostrel-core-from-the-raw-authorization-header-so-both-edges-share-one-judgement.md) say *metadata*, which is gRPC's word. On a listener that does not require client auth, `Authorization` carries the user token ([ADR 0297](0297-authorization-without-client-auth-carries-the-user-token-and-dedup-parity-is-pinned-with-client-auth.md)), which `CallerAuthentication::authenticate` would read as a client token.

## Decision

1. The edge identifies the caller (`CallerAuthentication::authenticate` and `party`) **before it reads the content type, the headers of the call or the body**; a refusal ends the request as it is told, and nothing else of the request has been judged.
2. On a listener that requires client auth, `Authorization` is the client's access token and `Ostrel-On-Behalf-Of: Bearer <jwt>` the user's. On one that does not, `Authorization` is the user's token, the client is anonymous, and `Ostrel-On-Behalf-Of` is not read. The admission identifies the caller again from the same two tokens, as it does for every edge.
3. The judgement stays one: `Rejection` is unchanged. **The text is the transport's**: `AdmissionError::outcome_via(CredentialCarrier)` and `Rejection::detail_via` say *metadata* for gRPC and *header* for HTTP, and `outcome()` is the gRPC wording.
4. The reading of a `Bearer <token>` credential has one home, `ostrel_core::admission::authentication::bearer_of`, used for `Authorization` and `Ostrel-On-Behalf-Of` alike.

## Consequences

An unauthenticated caller learns nothing of what the edge accepts. The token of a caller is verified twice (once by the edge, once by the admission); the key caches make the second a signature check.
