# 0293. The result of a call resource is decoded with the call's own revision, and a found call is always HTTP 200

- Status: Accepted; amended by [0325](0325-a-status-of-a-call-needs-its-revision-only-where-it-tells-a-result-or-a-declared-error.md)
- Date: 2026-12-13

## Context

[§24.4](../spec/24-edge-http.md) says `GET /v1/calls/{call_id}` answers the `CallStatus` "in JSON form, result included if completed and retained". It does not say whether the payload is base64 bytes inside the proto3 JSON of `CallStatus` or the decoded response. Acceptance clause 3 of M5 reads the result of a call longer than `max_sync_wait` from this resource, as a JSON client.

## Decision

1. **The result is decoded.** The body is JSON of the op's response type; a declared application error is JSON of its message type. Both are transcoded with **the revision the call ran under**, never the latest, so a field added since is not lost in a result read through another node. The results of a broadcast's branches are decoded the same way.
2. With `Accept: application/x-protobuf` the body is a binary `CallStatus`.
3. **The HTTP status is 200 whenever the call resource exists.** The outcome is data, in the body and in `Ostrel-Outcome`. A failure status would make a proxy's 502 indistinguishable from `RESPONDER_LOST`.
4. A call that is unknown, whose op the listener does not expose, or that the party may not see is 404 ([ADR 0165](0165-every-path-that-names-a-call-by-its-id-applies-the-listeners-expose-to-the-calls-op.md)). `RESULT_EXPIRED` is an outcome in a 200 body.

## Consequences

§24.4 is made explicit by an `[SD]` sentence. A JSON client uses the result without decoding base64 bytes. Reading a result needs the call's revision, which the call record keeps.

## Alternatives considered

The raw proto3 JSON of `CallStatus`: a client would decode base64 bytes with a schema it may not have. A failure HTTP status for a failed call: indistinguishable from a proxy's error.
