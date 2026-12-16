# 0571. A claimed invocation whose key the provider could not give is opened again within the call's time

- Status: Accepted
- Date: 2026-12-16

## Context

[0569](0569-a-claimed-invocation-says-whether-its-call-encrypts-and-a-payload-that-cannot-be-opened-ends-its-call.md)
ended a call at its first delivery when the provider could not be reached for the key that opens its payloads, and
left asking again to the result side of the stage. A transient failure of a provider that comes back within the
call's time should not end a call the Responder could have served.

## Decision

- Delivery asks again, as the admission does: a key failure the provider marks transient (as against a refusal) is
  retried after the backoff floor on the injected clock, while the wait leaves the admission try floor of the call's
  remaining time, measured on Backend time as the node reads it. At the bound the try is made; one under it, the
  call ends.
- A refusal, a payload that is no envelope for the call, and a call out of time end the call `INTERNAL` as
  before, with `KEY_UNAVAILABLE` and `PAYLOAD_CORRUPT` respectively, through `resolve`.

## Consequences

A provider outage shorter than a call's time is invisible to the Responder, and a longer one ends calls at their
first delivery that finds no time left. The last paragraph of the Consequences of 0569 no longer holds.
