# 0473. The attributes of a call's user that the spans show are stored on the call at admission and payload encryption must cover them

- Status: Accepted. Amends [0446](0446-the-attributes-of-a-calls-user-are-on-the-admission-span-only.md). Amended by [0477](0477-the-attributes-of-a-calls-user-are-stored-only-for-a-call-whose-trace-is-sampled.md)
- Date: 2026-12-15

## Context

[0446](0446-the-attributes-of-a-calls-user-are-on-the-admission-span-only.md) put the attributes named by
`observability.trace_user_attributes` on the admission span only, because the record kept none, so the spans of the
node that ended the call could not show them. They are the user's data and personal data in the config's own words
(opt-in, PII).

## Decision

- `CallRecordInit.trace_user_attributes` keeps the attributes of the user that the node lists and the user has, in
  the order listed, already cut as the admission span cuts them, written once at admission. It keeps nothing when the
  list is empty, when the user has none of the listed names, and when the node has no OTLP endpoint (its spans are
  never exported, so the data would be at rest for nothing). A call that keeps none has no field.
- The node that ends the call shows on the call span and on each attempt span, claimed or not, the stored
  attributes its own config still lists, in the order the record kept them. An attribute an operator removed from the
  list since the call was admitted is not shown.
- Both Backends keep `init` whole, so no adapter changes: the conformance case F387 pins that every kind of value
  is returned as admitted. The Redis layout version does not move (a field of a message that is kept as a blob).
- The attributes are user data at rest. The Admin API's call detail destructures `CallRecordInit` with the field
  ignored and a planted-value test pins that no stored attribute leaves through it. **Payload encryption (M7) must
  cover this field** with the request, forward blob and metadata, and `DEFERRED.md` says so for M7.

## Consequences

- Until M7, with a Backend that stores the record in the clear, the listed attributes of every call of a node that
  exports are readable there for as long as the record lives. The opt-in is the only protection.
