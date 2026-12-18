# 0618. A stream interruption carries an optional detail code

- Status: Accepted
- Date: 2026-12-17

## Context

A gap in the sequence of a stream's channel must end the stream `STREAM_INTERRUPTED` with the detail code `SEQ_GAP`. The resolution that interrupts a stream carried no detail, so the core could not say why.

## Decision

- `ResolveReason::StreamInterrupted { detail_code: Option<String> }`. The outcome the Backend decides carries the detail code, for a call nobody claimed at once and for a running one as the outcome pending while its attempt stops; the reason its attempt is told to stop for is still `STREAM_INTERRUPTED`. An empty code is `Invalid` and ends nothing.
- Conformance first: F416. The core that notices a gap and sends `SEQ_GAP` is the streaming stage; this change gives it the port.

## Consequences

Every existing use says `detail_code: None`.
