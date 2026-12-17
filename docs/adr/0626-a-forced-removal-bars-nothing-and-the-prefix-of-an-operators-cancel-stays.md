# 0626. A forced removal bars nothing, and the prefix of an operator's cancel stays

- Status: Accepted. Keeps [0391](0391-a-forced-removal-is-found-in-the-live-listing-answers-what-it-removed-and-bars-nothing.md) and [0406](0406-an-operators-cancel-names-the-control-subject-with-a-prefix-a-client-id-may-not-have.md)
- Date: 2026-12-17

## Context

Two questions were left to the maintainer: whether a forced removal should bar the instance for a time, and whether the `control:` prefix of `cancel.by` is the wanted way to tell an operator's cancel from a party's. Decision 36 of M7 took the plan's defaults.

## Decision

A forced removal **bars nothing**: an operator who wants an instance gone for good disables its client. The prefix **stays**: `by` is `control:` and the subject for an operator, no registered Client id may begin with it, the audit record names the surface and the call record does not. Both are `[SD]` sentences of §29.1 and §17.2.

## Consequences

If the maintainer overrules, the bar is built by registration id with its expiry and lift, or the surface is added to the call record.
