# 0477. The attributes of a call's user are stored only for a call whose trace is sampled

- Status: Accepted. Amends [0473](0473-the-attributes-of-a-calls-user-that-the-spans-show-are-stored-on-the-call-at-admission-and-payload-encryption-must-cover-them.md)
- Date: 2026-12-15

## Context

[0473](0473-the-attributes-of-a-calls-user-that-the-spans-show-are-stored-on-the-call-at-admission-and-payload-encryption-must-cover-them.md)
stores the listed attributes of a call's user for every call of a node that exports. Admission already knows the
trace's sampling decision when it writes the record, and since the Backend answers `CallMove.sampled` the node never
reads an unsampled call back for spans. With `sample_ratio: 0.01`, 99 % of the calls would keep personal data at
rest for spans that are never exported.

## Decision

- `CallRecordInit.trace_user_attributes` is written only when the trace admitted with the call is sampled, read by
  `ostrel_backend::types::is_sampled` on the trace stored in the same record. An unsampled call stores no field.
- All the other rules of 0473 stand. A node with no exporter still stores none.

## Consequences

- Personal data at rest for spans is limited to the calls whose spans can be exported.
- **Limit (what one call can store):** `trace_user_attributes` has no cap and does not refuse a name listed twice, so
  one call can store the listed names times at most 64 characters each, or 16 entries of 64 for a list value, and a
  name listed twice is stored and shown twice. The bound is the length of the configured list; no request or
  record limit counts it. Left as it is: the list is the operator's.
