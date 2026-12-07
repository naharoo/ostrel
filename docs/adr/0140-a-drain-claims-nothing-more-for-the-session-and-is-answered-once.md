# 0140. A drain claims nothing more for the Session and is answered once

- Status: Accepted. Amends [0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md)
- Date: 2026-12-07

## Context

[ADR 0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md) fixes the frame and its ordering guarantee and leaves how the node keeps the guarantee, and what a second `Drain` does, to the node.

## Decision

A Session whose `Hello` lists `drain_ack` has its first `Drain` answered by one `Drained`; every later `Drain` is answered by nothing and is not an error. From the first `Drain` the node claims nothing for the Session: not for a grant that follows it and not at a claim tick. The Session serves one frame or one claim at a time, and a claim writes every invocation it returned before the next frame is read, so a claim in flight when `Drain` arrives completes first and every invocation it claimed precedes `Drained`; a claim the Backend failed definitely (not executed, a conflict, an invalid request) claimed nothing and leaves `Drained` the only frame. A claim whose answer was lost (`Ambiguous`) may have claimed invocations that only a repeat of it returns, so a draining Session repeats it as it was made, with the same claim id and the same `max` the Backend would otherwise refuse as another claim, once at each claim tick and with no credit needed; what the repeat returns is sent, and `Drained` is sent only once no claim of the Session is unanswered. While the answer stays lost `Drained` is not sent, and the responder's `drain_timeout` bounds its wait as ADR 0135 says. A Session without `drain_ack` repeats such a claim the same way and owes no frame. Results, heartbeats, re-authentication and cancels are read and answered after `Drained` until the responder closes. The node's own drain (`GoAway`) after `Drained` still ends the Session with `GoAway`; one that came first ends it before any `Drain` is read.

From the first `Drain` the Session's registrations also advertise zero credits at the next renewal, a `GrantInvocations` that follows adds nothing, and a `Register` that follows is refused: the Session is closed with `INVALID_ARGUMENT`, the status the Session gives any frame it does not allow in its state, and the message "a session registers nothing once it has sent its drain". Advertised credits feed the selection of a group, so a Session that will claim nothing more must not attract calls it would only hold. This binds a Session without `drain_ack` too: `Drain` means the responder takes no more invocations whether or not the node answers it, so that Session differs from one with `drain_ack` only in that nothing is answered.

The node lists `drain_ack` in every `Welcome`.

## Consequences

An invocation the node claimed before it read `Drain` is never lost to `RESPONDER_LOST` on a responder that waits for `Drained`; a call still queued is claimed by another registration of its group.
