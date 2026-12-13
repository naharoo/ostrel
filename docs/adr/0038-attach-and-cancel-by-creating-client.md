# 0038. Attach and cancel by the creating client

- Status: Accepted. Amended by [0276](0276-the-party-that-made-a-call-cancels-it-from-its-own-stream-whatever-the-cancel-rule-says.md). Extends L68 in [0008](0008-cancellation.md) and the authorisation model in [0012](0012-authentication-and-authorization.md). Amended by [0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md)
- Date: 2026-12-03

## Context

Attach and cancel are authorised by dedup scope (L68). For long-running on-behalf-of calls, the user token that defined the scope may expire before the call ends, so the same client could no longer re-attach to or cancel its own call. Goal G4 requires long-running calls to survive such reconnects.

## Decision

`Attach`, `GetCall` and cancel by `call_id` are authorised for the creating client (same `client_id`), in addition to parties in the same non-empty dedup scope. Cancel by key remains scope-only.

## Consequences

- Expired user tokens never block re-attach of long-running on-behalf-of calls.
- Any workload holding the creating client's identity can attach to or cancel any of that client's calls, regardless of which user they were made for; client identities must be scoped accordingly.
- Call records must store the creating `client_id`.
