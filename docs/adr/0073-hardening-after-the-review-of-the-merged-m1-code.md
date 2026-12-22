# 0073. Hardening after the review of the merged core, control and Redis code

- Status: Accepted
- Date: 2026-12-04

## Context

A review of the merged Redis notifications, core admission and minimal control port against [`CODESTYLE.md`](../CODESTYLE.md) found six things the rules decide differently from the code: the control port named what refused a credential in the body it answers an unauthenticated caller; an invalid bearer token left no audit trail; a family of conversions defaulted or saturated without saying so, where the rules ask code to fail loudly; a policy snapshot's zero limits said nothing about what a zero means; the pub/sub reopen delays were written in both the spec and the adapter; and the peer address an audit line names depends on how the composition root serves the router.

The control port's refusals already had a precedent to follow. The token endpoint answers a description only for a malformed request, never for a refused credential, so an answer never reveals which Clients exist ([`oauth/response.rs`](../../crates/ostrel-edge-http/src/oauth/response.rs)).

## Decision

1. **A refused credential gets one fixed detail.** The control port ([§25.4](../spec/25-auth.md)) answers `the bearer token is not valid` for every `ControlAuthError::Token` and `MissingSubject`, and `WWW-Authenticate: Bearer` with it. `IssuedTokenError` names the issuer it does not trust, the attribute it requires and whether the claims merely expired; in the body those let an unauthenticated caller enumerate the trusted issuers and the required claims, and tell an expired token from a forged one. A **malformed request** keeps its description — no `Authorization` header, a header that is not text, another scheme, an empty token — because it describes the request the caller sent, not the credential the port holds. This follows the token endpoint and **amends [ADR 0071](0071-minimal-control-port-contract-check-and-push.md) point 4**, which said only that an invalid token answers `401`.

2. **`control.denied` records every control refusal.** The cause the body withholds reaches the audit log of [§28.4](../spec/28-observability.md) instead, so a refused token is visible to an operator and token guessing is countable. A request refused before its token named a subject has no subject to name, so its actor is **the peer's address alone** and the line carries an empty subject; `Actor::unauthenticated` is the one place that decides it. This **amends [ADR 0071](0071-minimal-control-port-contract-check-and-push.md) point 5**, which listed `control.denied` for a token that grants no role only.

3. **Every default and saturation states what it is.** Where the invariant is ours, it is stated: a `Ts` is never before the Unix epoch, because `Ts::try_from` is its only constructor and rejects a negative instant, so reading its microseconds as unsigned cannot fail. Where a fallback was dead and an error already existed, the error takes over: a timeout no `i128` of microseconds can hold now takes the deadline's own rejection instead of becoming `i128::MAX`. Where saturation is the faithful mapping it stands and says so, in one home: a duration no `u64` of milliseconds can hold saturates, which is a `stop_grace` the Backends never see end; an entry count past a `u32` is over every configured maximum either way; a jitter window saturates; a body whose announced length this node cannot read is still read under the limit; an absent media type is a media type the reader refuses. Nothing silently clamps a value a caller or an operator can observe.

4. **A zero limit in a policy snapshot is a limit its kind does not use.** No new semantic rule is needed: `QUOTA_DEFINITION` ([§9.6](../spec/09-registry.md)) already requires a known kind and every limit that kind uses (`RATE` ⇒ `rate_per_second > 0` and `burst ≥ 1`; `CONCURRENCY` ⇒ `max_in_flight ≥ 1`), and `QUORUM_VALUE` already requires `quorum ≥ 1` when the collect policy is `QUORUM`. A quota that declares no limit at all is therefore already refused, and a quota that sets only `max_in_flight` is accepted, as it must be. The snapshot carries the kind and the collect policy, so a reader can tell which limits are in use; what was missing was saying it, which `ostrel.internal.v1.PolicySnapshot` ([Appendix A](../spec/a-protobuf-files.md)) now does.

5. **The pub/sub reopen delays belong to the adapter.** [§21.1](../spec/21-backend-redis.md) marks the reopen backoff `[SD]`, so the delays are the Redis adapter's tuning, not a product requirement; the spec names the behaviour and `FIRST_REOPEN_DELAY` and `LAST_REOPEN_DELAY` are the one home that can be retuned without a spec change. This **amends [ADR 0069](0069-redis-expiry-sweeping-results-notifications-and-calls.md)**, which wrote the two numbers into the spec as well.

6. **The audit line's peer address is a requirement on the composition root.** `peer_address` reads `ConnectInfo<SocketAddr>`, which is present only when the router is served with `into_make_service_with_connect_info`. Serving it without that leaves every audit line of the control port without an address, silently. The binary that composes the control port must serve the Admin API's router that way; nothing in the port can enforce it.

## Consequences

- An unauthenticated caller learns only that its token is not valid; an operator reading the audit log learns why. Diagnosing a refused token now needs the node's log rather than the answer, which is the point.
- Every control refusal appears in the audit log, so the log carries lines whose subject is empty. A reader keys those to the peer address.
- The reopen delays can be retuned in the adapter alone; a reader looking for the numbers finds them in the code, not the spec.
- No semantic rule was added, so no new rule code enters the registry's wire codes or the CLI's output.
- If the composition root forgets the connect info, the control port's audit lines name no address. A test of the binary's wiring is the only place that can catch it.

## Alternatives considered

- **Keeping the cause in the 401 body for operability.** Rejected: it is the answer an unauthenticated caller gets, and the project already decided this for the token endpoint. The audit log carries the cause for the operator who is entitled to it.
- **An `Option<String>` subject on the audit actor.** Rejected: it would change the field's shape in every audit line, including the lines of authenticated actors, to express something only the refused ones need. A constructor that names the choice costs nothing and leaves the log's schema alone.
- **Adding a semantic rule that a quota declares at least one limit.** Rejected: `QUOTA_DEFINITION` is that rule, per kind. A second rule would be a second home for the same knowledge and a second code for the same refusal.
- **Keeping the reopen numbers in the spec and deriving the code from them.** Rejected: code cannot derive a constant from prose, so the two would still be two homes, and the spec marks the choice `[SD]` in the first place.
