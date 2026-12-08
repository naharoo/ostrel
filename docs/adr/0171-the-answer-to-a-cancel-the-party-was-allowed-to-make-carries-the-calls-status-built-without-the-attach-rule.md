# 0171. The answer to a cancel the party was allowed to make carries the call's status, built without the attach rule

- Status: Accepted
- Date: 2026-12-08

## Context

A cancel is decided by the op's `authz.cancel`; its answer carries the call's status and was built by the same read a `GetCall` uses, which applies the attach rule (the creating Client, or a party in the same scope) after the listener's `expose`. A party that `authz.cancel` allows and the attach rule refuses, such as a role the cancel rule names, cancelled the call and was answered `NOT_FOUND`, as if it had changed nothing. The answer also hid the call id the party had just acted on ([§17.1](../spec/17-cancellation-detach-attach.md)).

## Decision

- The answer to a cancel the party was allowed to make, by call id and by key, is the call's status built without the attach rule. The party caused the change it reads, and [§17.1](../spec/17-cancellation-detach-attach.md) already says the answer carries the call id.
- The listener's `expose` still decides first: a call the listener the cancel arrived on does not show, and an unknown call, are `NOT_FOUND` (`unknown call`), as before.
- `GetCall` and `Attach` keep the attach rule.
- The core offers it as `Attachments::look_up_after_cancel(call_id, listener)`, which takes no party because nothing in it depends on one; the gateway's use case of the same name replaces the look-up in both cancel paths.

## Consequences

A party can read the status of a call it cancelled even where it could not read it before; it learns nothing it did not already change, and only after `authz.cancel` allowed the cancel. A party the cancel rule refuses is still answered `NOT_FOUND` by the cancel itself, before any status is read. The example contracts' `authz.cancel` expressions are the attach rule's own, so no end-to-end scenario can show a party the one allows and the other refuses; the core and gateway tests pin it.
