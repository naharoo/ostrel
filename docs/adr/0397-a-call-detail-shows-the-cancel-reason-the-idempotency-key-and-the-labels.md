# 0397. A call detail shows the cancel reason, the idempotency key and the labels

- Status: Accepted. Amends [0377](0377-a-call-detail-names-every-field-it-shows-and-leaves-out-what-a-caller-or-a-responder-wrote.md)
- Date: 2026-12-15
- Relation: Amends [0377](0377-a-call-detail-names-every-field-it-shows-and-leaves-out-what-a-caller-or-a-responder-wrote.md)

## Context

[ADR 0377](0377-a-call-detail-names-every-field-it-shows-and-leaves-out-what-a-caller-or-a-responder-wrote.md) is titled "leaves out what a caller or a Responder wrote" and its Consequences say the answer carries no text a caller wrote, while its Decision lists the cancel mark and the stopping mark as shown, and its test planted a cancel reason and expected it back. The rule written and the behaviour disagreed. Nothing involved is a secret: the reason already reaches the Responder and the audit log, the idempotency key is the caller's own key for the call, and a label is a Responder's own description of itself.

## Decision

The call detail shows the text a caller or a Responder wrote only where an operator needs it to understand the call: the cancel's `reason` and `by`, the same reason on the `stopping` mark of each attempt it stops, the `idempotencyKey`, and the `labels` of an attempt and of a registration. It leaves out the forwarded user token, every payload, the text of an error (`message` and the payload it carries) and of a progress message, the Session id, the tracestate and the baggage. Its row in the spec says so, and the test is named for what leaves and what does not, and asserts each shown value.

## Consequences

An operator reading a call sees the reason a caller gave for cancelling it. A caller that puts a secret in a cancel reason or an idempotency key shows it to a viewer; neither is documented as a place for one.
