# 0605. An action is a form in a dialog whose answer replaces the form, a role that lacks it is answered 403 and audited, and an unconfirmed write is shown as such

- Status: Accepted
- Date: 2026-12-17

## Context

The milestone asks each action to have a confirmation naming what it will do, a reason where the use case takes one, and the result or the problem shown in place, an unconfirmed write shown with the advice not to repeat it before reading the state, and a direct POST without the role to be answered 403 and audited `control.denied`.

## Decision

Each action is a `POST` of `/ui/...` (cancel, bulk cancel, force removal, contract deletion, contract check, payload reveal) sent by htmx from a `<dialog>` that names what it will do. The UI checks the token, the origin and the role before it asks the Admin API, answers a role it lacks with 403, an `Needs the <role> role` fragment and a `control.denied` record of the surface `ui`, and never reaches the write. The answer is a fragment that takes the place of the dialog's form: the route's status is kept and htmx is told (`htmx:beforeSwap`) to swap a 4xx or 5xx answer too. An unconfirmed write (the route's `unconfirmed` problem) is shown as a warning that the action may or may not have been applied, with a link to read the state. A bulk cancel shows the count and, when more calls match, a Repeat form that carries the filter and the reason. A payload is fetched only by its Reveal button (a POST), the answer is `no-store`, and an operator's reveal is refused by the UI before any payload is read.

## Consequences

A result is shown once; reading it again is a reveal again, audited again. The dialogs need the browser's `<dialog>`; where a browser has no invoker commands the product script supplies the two (`show-modal`, `close`).

## Amendment (round F1)

An action reads its body only after its origin, its header token and its role are checked, at most 64 KiB (16 MiB for the contract check, whose descriptor set is the largest thing a form sends); a body over its limit is answered 413 and nothing is done. A form whose token is in its body is read first, at the same limit. The "Cancel matching" dialog says where the `since` window of the list is not applied, since the route cancels by op, client, tenant and state alone.
