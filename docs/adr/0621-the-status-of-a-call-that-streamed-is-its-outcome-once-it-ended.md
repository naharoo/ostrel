# 0621. The status of a call that streamed is its outcome once it ended

- Status: Accepted. Amends [0337](0337-a-call-of-an-op-that-streams-is-refused-to-an-attach-and-a-status-read-in-the-core.md)
- Date: 2026-12-17

## Context

[ADR 0337](0337-a-call-of-an-op-that-streams-is-refused-to-an-attach-and-a-status-read-in-the-core.md) refused an attach and a status read of a call whose op streams, as §17.4 allowed. A caller who lost its stream learned its outcome only by cancelling, though §11.1 and §12 promise `BACKEND_AMBIGUOUS` the call id "so the caller can attach" and §24 says the resource is `200` whenever it exists.

## Decision

A status read (`GetCall`, `GET /v1/calls/{id}`) of a call that streamed is answered once the call ended, with its outcome and no item and no response, whatever the bytes of the Responder's result; while the call runs it is still refused `PATTERN_UNSUPPORTED`, and an attach of such a call is refused whatever its state. §17.4 changes: its sentence was the maintainer's and decision 32 of M7 changes it.

## Consequences

The answer of a cancel was already the call's status for a party the attach rule admits. A streaming call whose result was not retained is told `RESULT_EXPIRED` as any call is.
