# 0350. The servability check of the admission is the one home of which exchange patterns an HTTP listener carries

- Status: Accepted. Amends [0332](0332-an-invoke-over-an-event-stream-is-served-for-a-request-response-op-and-an-op-that-streams-is-refused-and-cancelled.md) and [0336](0336-an-event-stream-is-told-to-reconnect-on-a-drain-whatever-it-follows-and-an-op-that-streams-is-refused-without-a-guard-that-no-admission-reaches.md)
- Date: 2026-12-14

## Context

ADR 0332 says that an invoke over an event stream of an op whose caller sends items "is still 406" and that its call is cancelled, and ADR 0336 rejects a guard that no admission reaches. The edge kept the guard: `follow_accepted` refused `STREAM_REQUEST` and `CHANNEL` with `406 ACCEPT_UNSUPPORTED` and cancelled the call. No call admitted on an `http` listener has either pattern: `listener_supports` in `ostrel-registry` answers true for `http` only with `REQUEST_RESPONSE` and, with unicast dispatch, `REQUEST_STREAM`, and the admission refuses every other pattern as `ListenerUnsupported` before a call exists, which is `400 PATTERN_UNSUPPORTED`. Only tests that forged the admitted pattern reached the branch.

## Decision

The servability check of the admission, `listener_supports`, is the one home of the rule that an `http` listener carries no op whose caller sends items. The edge holds no second copy: an op of `STREAM_REQUEST` or `CHANNEL` is refused `400 PATTERN_UNSUPPORTED` by the admission whatever the `Accept` header says, and the branch of the edge that answered `406` and cancelled the call is deleted with its two tests. A test through the real admission pins the refusal for both patterns on an `http` listener.

## Consequences

- No code of the edge decides a call's fate from a pattern the admission already refused.
- The sentence "still 406" of ADR 0332 no longer holds; an op that streams to the Responder from its caller never reaches the edge's event stream.
- If a listener kind ever carries such an op, the edge needs a rule then, written with the first op that reaches it.
