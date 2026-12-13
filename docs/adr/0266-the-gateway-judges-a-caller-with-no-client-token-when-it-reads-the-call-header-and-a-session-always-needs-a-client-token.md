# 0266. The Gateway judges a caller with no client token when it reads the call header, and a Session always needs a client token

- Status: Accepted. Amends [0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md). Amended by [0264](0264-the-party-of-an-invoke-is-the-caller-its-admission-identified.md): decision 3 does not hold, the party of an `Invoke` is the caller its admission identified
- Date: 2026-12-13

## Context

[§23.1](../spec/23-edge-grpc.md) says an RPC with a missing or invalid token is `UNAUTHENTICATED` "before any frame is processed", and that on a listener with `require_client_auth: false` user tokens are used as on `CallHeader.on_behalf_of`. The two cannot both hold for a caller that holds a user token alone: the user token lives in the `CallHeader` (or in the header of an `Attach`, or in the request of a `Cancel` and a `GetCall`), which is a frame, so refusing a tokenless RPC from the metadata alone refuses every such caller before it can present the only credential it has. Admission ([0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md)) already serves it; the edge did not.

A Responder `Session` has no header with an `on_behalf_of`. The same relaxation, applied to it, would let a Session with no token at all open on a public listener, as the anonymous client, and register to serve ops.

## Decision

1. **The edge defers.** On a listener with `require_client_auth: false`, the authentication of an RPC judges a client token that is offered (an invalid one is refused `UNAUTHENTICATED` as everywhere) and otherwise identifies nobody from the metadata. The party of the RPC is established once its header or request is read: from the client token and the user token it names, by the rule admission uses. An RPC that carries neither token is refused by that rule with `UserTokenRequired` (`REJECTED/UNAUTHENTICATED`, detail `a user token is required`) as the first builder's work already gives it. On `Invoke` and `Attach` that refusal travels in a `Final` frame, as every refusal of a call does, instead of a gRPC status; on `Cancel` and `GetCall` it is the `UNAUTHENTICATED` status. A listener that requires client auth is unchanged: it refuses a missing or invalid client token before any frame.
2. **A Session always needs a client token on a public listener.** A Session carries no header, so no user token can stand for it, and the client a Session authenticates as is the identity every registration and every attempt it serves is authorized against. `Session` has its own gate: on a listener with `require_client_auth: false` an RPC without a client token is refused `UNAUTHENTICATED` with the message of a missing client token, whatever else the RPC carries. A listener that requires client auth already refuses a tokenless Session (or admits it as the client an open cluster has, as before).
3. **The party of an `Invoke` is established after admission.** Admission verifies the tokens and writes the call; the gateway then reads the party once for what the call's own stream does as that party (its cancel, its log context). A party that cannot be established after a successful admission (the token expired between the two reads, which are one request apart) ends the caller's stream with the refusal; the admitted call is not undone by it and finishes as any call whose caller left.

## Consequences

- A caller holding a user token alone is served end to end by the gRPC edge, which is the first acceptance clause of M4.
- §23.1's sentence changes for a public listener: a call with no token there is refused when the header is read, not before any frame. The refusal is the same outcome admission gives everywhere.
- Reading the party after admission verifies the user token a second time; the keys it needs are cached by then, so the second read costs no fetch.
- A public listener that wants to take Responders must hand them client tokens; the listener is a deliberate hole ([0201](0201-a-client-auth-listener-without-an-auth-client-section-is-a-structural-violation.md), [0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md)) for callers only.

## Alternatives considered

- **Refuse a Session on a public listener altogether.** Stricter, but a node with one public listener and a mixed fleet would have no way to take Responders from outside the mesh, and the client token is a sound credential for them.
- **Carry the party out of admission in the admitted call.** One verification instead of two, at the price of a field on a type built in twenty places; the second read is cached and cheap, and the field can be added when something else needs it.
