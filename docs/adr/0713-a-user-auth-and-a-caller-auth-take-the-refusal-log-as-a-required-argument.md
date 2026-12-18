# 0713. A user auth and a caller auth take the refusal log as a required argument

- Status: Accepted. Amends [0308](0308-the-refusal-of-a-user-token-is-said-once-in-an-interval-for-each-kind.md)
- Date: 2026-12-19

## Context

[ADR 0308](0308-the-refusal-of-a-user-token-is-said-once-in-an-interval-for-each-kind.md) throttles the line that says why a user token was refused, on a monotonic reading the node chooses, and left every direct construction of a `UserAuth` or a `CallerAuth` on the process's own monotonic clock: a test or an embedding that built one itself said a refusal once for each real interval where its own clock's was expected, and nothing in a signature said so.

## Decision

- `UserAuth::verified` and `CallerAuth::new` take the `RefusalLog` as a required argument. The process-clock default and `UserAuth::logging_refusals_by` are gone; every caller of either chooses the log it means.
- `RefusalLog::silent` is public: the log of an auth that is not to say refusals. A dev node reads a token's claims unverified, refuses none and so holds it (`UserAuth::unverified_claims`); a fixture that does not test the saying passes it.
- A node's `CallerAuth::new` is given the node's log, though `with_user_auth` replaces the auth it builds, so that the one the node keeps is on the node's clock in any order of the calls.

## Consequences

A construction that forgot the log does not compile. A test that wants the saying builds a log on a clock it moves, as `user_auth_test.rs` and the caller auth's own test do.
