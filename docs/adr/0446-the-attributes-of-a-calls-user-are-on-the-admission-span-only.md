# 0446. The attributes of a call's user are on the admission span only

- Status: Accepted. Amended by [0459](0459-a-never-logged-name-in-trace-user-attributes-is-refused-at-config-check-as-in-log-user-attributes.md), [0473](0473-the-attributes-of-a-calls-user-that-the-spans-show-are-stored-on-the-call-at-admission-and-payload-encryption-must-cover-them.md)
- Date: 2026-12-15

## Context

`observability.trace_user_attributes` names the attributes of the call's user a span shows as `ostrel.user.<name>`.
The record keeps no user attributes, and the node that ends a call is often not the node that admitted it.

## Decision

A user attribute is made only where the node holds the user: the admission span. It is made only for a name the config
lists and that the never-logged rule does not refuse, and its text is cut as a log line's is, by the same function. The
call and attempt spans carry none, rather than a value read from the memory of a node that may not be the admitting
one.

## Consequences

An operator sees the user's attributes on the span of the admission, not on the call's. Putting them on every span
needs them stored on the call, which is a DEFERRED row.
