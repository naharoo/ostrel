# 0302. A JSON request is transcoded inside the admission, against the revision it resolves

- Status: Accepted
- Date: 2026-12-13

## Context

A JSON body is not the request a Responder is given: it is turned into protobuf by the descriptors of a revision of the op's contract. If the HTTP edge transcoded with the latest revision it knows while the admission resolved a different one (a push lands between the two), two callers sending the same request would be hashed differently and the duplicate would end `IDEMPOTENCY_CONFLICT`; the same request over gRPC and over HTTP would diverge silently, which only the first acceptance clause of M5 would notice. The request hash ([§14.2](../spec/14-idempotency-dedup.md)) is taken of the protobuf the call is recorded with.

## Decision

1. **Transcoding happens inside the admission**, against the revision the admission resolves for the op and records the call under. `AdmissionRequest` carries `payload_form` (`Protobuf` by default, or `Json`), and the admission turns a `Json` payload into protobuf with `json_to_protobuf` before it checks the type, the size and the validation rules. The edge never holds a revision.
2. The op's limit on the request is measured on the protobuf the JSON becomes, which is what [§24.6](../spec/24-edge-http.md) says; the edge bounds only the raw body by `max_body_bytes`.
3. The unknown keys of the JSON follow the op's `json_unknown_fields` policy of that revision, with `Unspecified` read as `REJECT`.
4. A body that is not the JSON of the message ends the call `REJECTED/INVALID_ARGUMENT` with the reason in the detail, and nothing is written.
5. The result of a call is decoded the other way with **the call's own revision**, never the latest ([ADR 0293](0293-the-result-of-a-call-resource-is-decoded-and-a-found-call-is-always-http-200.md)); that is the work of the part that answers.

## Consequences

The two edges share one transcoding and one hash, whichever revision is latest when the request arrives. The core gains a module of two functions and the `serde` feature of `prost-reflect`. The gRPC edge sets `payload_form: Protobuf` and is unchanged.
