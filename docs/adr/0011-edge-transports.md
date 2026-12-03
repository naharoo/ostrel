# 0011. Edge transports

- Status: Accepted. Caller disconnect on HTTP SSE streams amended by [0034](0034-stream-caller-disconnect-cancels.md)
- Date: 2026-12-03

## Context

Clients reach Ostrel through Listeners. Internal server-side clients want a durable binary protocol; external integrations want plain HTTP. This decision defines the pluggable Edge model, the fixed gRPC gateway service, the HTTP+SSE mapping and how visibility labels control what each Listener serves. These items come from the former ledger section "Edge".

## Decision

- **L86.** Edge transports are pluggable; multiple listeners run simultaneously (e.g. gRPC internal + HTTP+SSE external), each with own config (port, TLS, auth policy).
- **L87.** gRPC listener exposes Ostrel's own fixed gateway service: `Invoke` (bidi, one per call, every exchange pattern; first frame = call header), `Attach(call_id)`, `Session` (bidi, one per responder process: registrations, invocations, results, heartbeats, cancels, credits, re-auth). Payloads opaque bytes + type name.
- **L88.** HTTP+SSE listener: request-response `POST /v1/ops/{pkg.Service}/{Method}` JSON (proto3 JSON transcoded by Ostrel via descriptors; `application/x-protobuf` also accepted); `Prefer: respond-async` → 202 + `Location: /v1/calls/{call_id}`; poll GET or SSE `GET …/events`; request-stream via `Accept: text/event-stream` (event per item, `id`=seq, final event outcome; backpressure via TCP); broadcast as SSE of branch results or collected JSON array; stream-request and channel NOT on HTTP in v1; errors map to HTTP status + RFC 9457 problem+json with outcome code.
- **L89.** Visibility labels in IDL `expose = ["internal","public"]`, default `["internal"]`; listeners declare labels served and required identities (`require_client_auth: false` on public listener allowed); registry rejects public ops whose exchange pattern isn't supported by any listener serving `public`.
- **L90.** Callers are server-side only; Linkerd service mesh does gRPC routing & per-request LB in k8s.

## Consequences

- The gRPC gateway service is fixed, so adding an operation never changes Ostrel's own protobuf API; payloads stay opaque bytes on that path.
- The HTTP edge must transcode proto3 JSON using the contract's descriptor pool, which ties it to the Registry cache.
- stream-request and channel operations cannot be exposed over HTTP in v1, and the Registry enforces this for `public` operations.
- Edges only translate transports to core use cases; they hold no business rules (see [0023](0023-clean-architecture-crate-dependency-rule.md)).
