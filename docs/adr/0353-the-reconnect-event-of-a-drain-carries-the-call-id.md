# 0353. The `reconnect` event of a drain carries the call id

- Status: Accepted. Amends [0336](0336-an-event-stream-is-told-to-reconnect-on-a-drain-whatever-it-follows-and-an-op-that-streams-is-refused-without-a-guard-that-no-admission-reaches.md)
- Date: 2026-12-14

## Context

[§6.5](../spec/06-deployment-runtime.md) step 3 says an event stream is sent "an `event: reconnect` event with the call id". The edge sent `data: {}`, arguing in ADR 0336 that the client holds the call id from `accepted`. A client that reconnects through a proxy, or that began reading after `accepted`, has no such event.

## Decision

The `reconnect` event of a drain carries `{"callId": "<id>"}`, the member name the status document and the `accepted` event use. The spec's words stand; ADR 0336's argument that an empty body suffices is withdrawn.

## Consequences

- A client told to reconnect names the call it reconnects to, whatever it saw before.
- The acceptance scenario and the edge test assert the exact document.
