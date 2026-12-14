# 0330. An ended call is followed as its current state, and what cannot be attached is answered as Attach answers it

- Status: Accepted
- Date: 2026-12-14

## Context

`GET /v1/calls/{id}/events` on a call that has already ended, and a reconnect after `event: reconnect`, must be race-free: a client that missed the end of the call has to learn how it ended.

## Decision

The route attaches through the same use case as `Attach`, so visibility, the attach rule and the `expose` of the listener are decided there: a call that is unknown, not exposed or not visible is `404` with one answer for all three. A call that has ended is sent its `final` at once and the stream closes; one whose result is no longer kept is sent a `final` of `RESULT_EXPIRED`; a call still going is sent `accepted` with its deadline, then followed. An `Accept` that does not list `text/event-stream` or a wildcard that covers it is `406 ACCEPT_UNSUPPORTED`. The revision is read from the record of the call itself.

## Consequences

- A reconnect is race-free because the current state is always sent first.
