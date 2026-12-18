# 0337. A call of an op that streams is refused to an attach and a status read in the core

- Status: Accepted. Amended by [0621](0621-the-status-of-a-call-that-streamed-is-its-outcome-once-it-ended.md)
- Date: 2026-12-14

## Context

The attach rule of the spec allows an attach, `GET /v1/calls/{call_id}`, `GET /v1/calls/{call_id}/events` and `GetCall` only for a `REQUEST_RESPONSE` call. The core read no exchange pattern, so the gRPC `Attach` and the HTTP `/events` followed a call of `REQUEST_STREAM`, `STREAM_REQUEST` or `CHANNEL` with no items and without cancelling it when the client left. Both edges agreed, and both were wrong.

## Decision

`Attachments::record_for`, which the attach and the status read share, refuses a call whose record names a streaming pattern with `CallRefused::NotAttachable`, answered `REJECTED/UNSUPPORTED` with `executed` `NO`, the detail code `PATTERN_UNSUPPORTED` and the call id. The check follows the attach rule, so a party the rule refuses is still told only that the call is not found. A cancel's answer does not pass through it: the party that made a stream may still cancel it and be told where it stands. The HTTP edge answers `400` through the status table of `REJECTED/UNSUPPORTED` with that detail code; the gRPC edge ends the attach with the outcome as a final frame. The detail code is reused from the pattern an HTTP listener cannot serve, as the same words say what is wrong.

## Consequences

- The gRPC behaviour changes with it, outside the stage that found it: a stream is no longer followed by an attach.
- Resuming a stream is not offered; the spec says so already.
