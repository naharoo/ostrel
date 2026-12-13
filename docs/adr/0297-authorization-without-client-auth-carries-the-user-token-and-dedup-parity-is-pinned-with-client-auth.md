# 0297. `Authorization` on a listener that does not require client auth carries the user token, and the dedup parity of the two edges is pinned where both identify the caller alike

- Status: Accepted
- Date: 2026-12-13

## Context

[§24.2](../spec/24-edge-http.md) says that on a listener with `require_client_auth: false`, `Authorization` is `Bearer <user JWT>` and the client identity is anonymous. Telling a client access token apart from a user JWT by its issuer would widen what a public listener accepts, and a caller identified differently on the two edges gets a different dedup scope, which is what acceptance clause 1 of M5 forbids.

## Decision

1. On an HTTP listener with `require_client_auth: false`, `Authorization: Bearer` is read as the **user JWT**, as §24.2 says. That sentence is normative and not `[SD]`.
2. Acceptance clause 1 (the same op over gRPC and HTTP with identical dedup behaviour) is **pinned on a listener with `require_client_auth: true`**, where both edges identify the caller alike. A second test records what differs on a public listener, so the difference cannot drift unnoticed.

## Consequences

Nothing widens. The difference between the two edges on a public listener is named by a test instead of discovered.
