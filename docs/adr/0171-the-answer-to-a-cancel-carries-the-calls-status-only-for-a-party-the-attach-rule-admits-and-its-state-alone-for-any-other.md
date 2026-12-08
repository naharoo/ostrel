# 0171. The answer to a cancel carries the call's status only for a party the attach rule admits, and its state alone for any other

- Status: Accepted. Amends [0142](0142-a-cancel-by-key-is-served-to-a-caller-that-lists-cancel_by_key-and-its-refusals-are-the-statuses-of-a-cancel-by-call-id.md)
- Date: 2026-12-08

## Context

A cancel is decided by the op's `authz.cancel`; reading a call is decided by the attach rule (the creating Client, or a party in the same scope), after the listener's `expose`. A party that `authz.cancel` allows and the attach rule refuses, such as a role the cancel rule names, cancelled the call and was answered `NOT_FOUND`, as if it had changed nothing, and the answer hid the call id it had just acted on ([§17.1](../spec/17-cancellation-detach-attach.md)). Answering it with the call's status instead (the first version of this decision) fixed that and opened a worse hole: the status carries the outcome, the response payload, the progress and the branches, so a party allowed to cancel read what it was never allowed to attach to.

## Decision

- The answer to a cancel the party was allowed to make, by call id and by key, depends on the attach rule, applied once, in the core (`Attachments::look_up_after_cancel(party, call_id, listener)`); the edge maps the answer and decides nothing.
- A party the attach rule **admits** is answered with the call's status, as a status read gives it.
- A party the attach rule **refuses** is answered with the call's state alone: the call id, its state, whether a cancel was requested, and, for a call that has ended, the name of its outcome code. Never an outcome detail, a response, a progress report, a branch, the deadline or any other metadata of the call. The stored result is not read for it.
- The answer describes the one record the node read; a call that finishes after that read is answered as the record said.
- The listener's `expose` still decides first: a call the listener the cancel arrived on does not show, and an unknown call, are `NOT_FOUND` (`unknown call`).
- `GetCall` and `Attach` keep the attach rule.

## Consequences

A party the cancel rule names and the attach rule does not learns that its cancel took effect and how the call stands, which its own cancel could tell it, and nothing else. A party the cancel rule refuses is still answered `NOT_FOUND` by the cancel itself, before any state is read. The end-to-end scenario of a cancel rule that names an operator the attach rule does not shows the state-only answer, and that a status read by the operator is still `NOT_FOUND`.
