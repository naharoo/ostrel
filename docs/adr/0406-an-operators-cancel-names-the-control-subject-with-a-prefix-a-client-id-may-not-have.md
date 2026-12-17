# 0406. An operator's cancel names the control subject with a prefix a Client id may not have

- Status: Accepted. Amends [0389](0389-an-operators-cancel-is-a-use-case-of-its-own-that-no-call-rule-judges.md), [0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md). Amended by [0422](0422-the-operator-prefix-is-refused-wherever-a-registered-client-is-built.md); [0626](0626-a-forced-removal-bars-nothing-and-the-prefix-of-an-operators-cancel-stays.md)
- Date: 2026-12-15

## Context

A party's cancel keeps the Client id as the `by` of the call's cancel record; an operator's kept the bare control
subject. Both are free text, and `GET /calls/{id}` shows `cancel.by` without the surface, so a control subject
equal to a Client id read as a party's cancel. [ADR 0389](0389-an-operators-cancel-is-a-use-case-of-its-own-that-no-call-rule-judges.md)
and the [§29.1.1](../spec/29-control-plane.md) row said `by` is the operator's subject.

## Decision

- An operator's `by`, for the single cancel and the bulk, is `control:<subject>`.
- `auth.client.clients[].id` may not begin with `control:`; `config check` refuses it with a violation naming the
  prefix. The prefix is `OPERATOR_BY_PREFIX` of `ostrel-config`, the one home of both uses.
- A Client id a federation or a CEL expression maps from a token is not known at config check and is not
  checked; the prefix tells an operator from a party only for the Clients the registry lists. A `DEFERRED.md` row
  asks the maintainer whether a prefix is the wanted way.

## Consequences

- A reader of a call tells an operator's cancel from a party's by the prefix.
- A config that names a Client `control:...` stops validating.
- The audit record's actor subject stays the bare subject: the record has its own surface.
