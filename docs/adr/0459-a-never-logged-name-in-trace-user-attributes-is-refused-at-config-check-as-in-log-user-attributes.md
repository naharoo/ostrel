# 0459. A never-logged name in trace_user_attributes is refused at config check, as in log_user_attributes

- Status: Accepted. Amends [0446](0446-the-attributes-of-a-calls-user-are-on-the-admission-span-only.md)
- Date: 2026-12-15

## Context

`observability.log_user_attributes` refuses a name whose value is never shown as a structural violation, but a name in
`observability.trace_user_attributes` was only dropped by the span code, so an operator who listed `api_key` got no
signal, and the cutting of a user's list and the test of what a move ended each had two homes.

## Decision

One config function refuses a never-logged name in either list, with its index in the key it was listed under
(`observability.trace_user_attributes[1]`). The span code no longer checks the rule, since no listed name can break it.
`cut_list` cuts a user's list for a log line and for a span alike, and `AttemptMove::ended_it` and
`CallMove::completed_it` say what a move ended for the metrics and the spans alike.

## Consequences

A config that lists such a name no longer starts; none that started before listed one that was shown.
