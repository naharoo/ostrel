# 1072. The load refuses what the send refuses: a reply, a raw invoke and an unknown field are checked, and a token body takes no form

- Status: Accepted. Amends [1068](1068-the-raw-forms-of-a-frame-are-checked-when-a-scenario-loads-and-resolved-when-the-runner-sends-it.md).
- Date: 2026-12-21

## Context

[1068](1068-the-raw-forms-of-a-frame-are-checked-when-a-scenario-loads-and-resolved-when-the-runner-sends-it.md) said the load can never accept a frame the send refuses for a form, and [1067](1067-the-conformance-frame-vocabulary-has-no-raw-field-number-and-wire-type-escape-hatch.md) that an unknown field in a frame is refused at load. Neither was true. The load walked only `send` frames, and kept a name the message does not have unchecked, so `{final: {outcome: {nope: {$raw_enum: 99}}}}` loaded and failed when sent. A `reply` message (the only way to answer `GetCall` and `Cancel`) was resolved at run and never checked at load. A token reply body is literal JSON, so `{$raw_enum: ...}` there was sent as written and did nothing. The client frames of the selftest driver's `raw_invoke` were resolved by the driver and never checked.

## Decision

One resolver, over the descriptor, serves the load and the send, and a frame it refuses is refused at load with `step N: the frame is no <message>: <refusal>`:

- a field the message does not have is refused with its path and the message (`` `final.outcome.nope` is no field of `ostrel.gateway.v1.Outcome` ``), the load rejecting what the reader's `deny_unknown_fields` would reject at send;
- the message of a `reply` to `Cancel` or `GetCall` is checked as a `send` frame is;
- a `$raw_enum` or `$unset` anywhere in the body of a token reply is refused, because the body is sent as it stands;
- the `send` frames of a command named `raw_invoke` are checked against the client frame of its `rpc`; the arguments of every other command stay unread.

The rule the checks keep is the one of the test helper: the load and the send return the same error for the same frame. It covers forms, bare numbers, enum names and unknown fields, not the type of a scalar, which only the reader checks.

## Consequences

A scenario with a misspelt or camelCase field, a form where nothing reads it, or a bare number in a reply fails the whole file before a driver starts. The token body and the reply path are the two places a form could be written and silently do nothing; neither can now.
