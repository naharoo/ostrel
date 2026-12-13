# 0301. A caller is identified in `ostrel-core` from the raw `authorization` header, so both edges share one judgement

- Status: Accepted
- Date: 2026-12-13

## Context

[ADR 0300](0300-the-seams-both-edges-share-live-in-ostrel-core-and-the-oauth-routes-in-ostrel-edge-http.md) moved the seams the HTTP edge needs, but not `CallerAuthentication`, which stayed in `ostrel-edge-grpc` working in `MetadataMap` and `Status`. `ostrel-edge-http` may not depend on `ostrel-edge-grpc`, so the HTTP edge would have had to write a second way of identifying callers. How a caller is identified decides its dedup scope, and a caller identified differently on the two edges would get a different scope, which the dedup parity the milestone requires forbids ([ADR 0297](0297-authorization-without-client-auth-carries-the-user-token-and-dedup-parity-is-pinned-with-client-auth.md)).

The judgement already lived in `ostrel_core::admission::caller`. The only transport in the old file was `MetadataMap`, to read one header, and `Status`, to render a refusal.

## Decision

1. `CallerAuthentication` and `AuthenticatedCaller` live in `ostrel_core::admission::authentication`. `authenticate` and `authenticate_session` take the raw `authorization` header value, `Option<&str>`, and return a `Rejection`; `party` is unchanged.
2. The two refusals of a header that is not a bearer token become `Rejection::AuthorizationNotText` and `Rejection::AuthorizationNotABearerToken`, both `UNAUTHENTICATED`, with the texts a gRPC caller reads today and **no detail code**. An edge that finds its header not to be text builds the first itself.
3. `ostrel-edge-grpc` keeps a thin `CallerAuthentication` of its own: `MetadataMap` in, the one header extracted, `rejection_status` out. What a gRPC caller sees does not change.
4. `AuthenticatedCaller` keeps its redacting `Debug`: its token is a live bearer credential.

## Consequences

The HTTP edge authenticates through the same type, handing it the value of its own `Authorization` header, and cannot drift from the gRPC edge on who a caller is. The tests of the judgement live in `ostrel-core`; the gRPC adapter keeps its own, which pass unchanged. [`ARCHITECTURE.md`](../ARCHITECTURE.md) is unaffected: it names no `CallerAuthentication` home.
