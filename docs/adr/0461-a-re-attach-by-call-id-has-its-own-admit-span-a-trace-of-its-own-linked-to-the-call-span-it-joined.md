# 0461. A re-attach by call id has its own admit span, a trace of its own, linked to the call span it joined

- Status: Accepted. Amends [0443](0443-the-call-and-attempt-spans-are-described-from-the-move-of-a-transition-and-one-read-of-the-calls-record.md)
- Date: 2026-12-15

## Context

§28.1 says a re-attach links to the call span like an attached duplicate does. ADR 0443 and the deferred row said a
re-attach made no `ostrel.admit` span, though the attach reads the record the span needs and needs no Backend change.

## Decision

A re-attach by call id that the node answered, finished call or one still running, hands the sink an `ostrel.admit`
span. A re-attach sends no trace context, so the span starts a trace of its own (sampled at the node's ratio) and is
its root, as the span of an admission with no context is; it carries the op, the call id and the caller's client,
dated by Backend time, and a link to the call span of the call it joined, in that call's trace. A re-attach that is
refused or finds no call is not described, since it joined nothing. No read is added: the span is made from the
record the attach already holds.

## Consequences

The caller SDK sends no context on a re-attach (ADR 0454), so the re-attach's trace is separate from the call's, joined
by the link alone; sending the context is deferred with the streaming spans. The deferred row of the re-attach is
closed, and the row it shared with the unclaimed attempt names the unclaimed attempt only.
