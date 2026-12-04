# 24. Edge: HTTP + SSE API

## 24.1 Scope

The HTTP listener supports `REQUEST_RESPONSE` (unicast and broadcast) and `REQUEST_STREAM`. `STREAM_REQUEST` and `CHANNEL` are **not** supported in v1 (`REJECTED/UNSUPPORTED`). All paths are under `/v1`.

## 24.2 Authentication and headers

| Listener `require_client_auth` | `Authorization` | User token |
|---|---|---|
| `true` | `Bearer <client access token>` | `Ostrel-On-Behalf-Of: Bearer <user JWT>` (optional) |
| `false` | `Bearer <user JWT>` (required if `accept_user_auth`) | — (client identity is anonymous: `client.id = ""`, no labels) |

Request headers (all optional):

| Header | Meaning |
|---|---|
| `Content-Type` | `application/json` (default) or `application/x-protobuf` (also accepted: `application/protobuf`) |
| `Accept` | `application/json`, `application/x-protobuf`, `text/event-stream` |
| `Idempotency-Key` | key for `key_header` ops |
| `Ostrel-Timeout` | duration ([§7.4](07-configuration.md) grammar, e.g. `30s`), tighten only |
| `Ostrel-Wait-For-Responder` | duration ([§7.4](07-configuration.md) grammar), tighten only |
| `Ostrel-Max-Attempts` | integer, tighten only |
| `Ostrel-Target-Group` | TARGETED only |
| `Prefer` | `respond-async` → async mode; `wait=<seconds>` for long-poll GETs (RFC 7240) |
| `traceparent`, `tracestate`, `baggage` | W3C trace context |
| `<allowed prefix>*` | custom metadata ([§23.3](23-edge-grpc.md) rule 5), e.g. `X-Ostrel-Meta-Region` |

Response headers: `Ostrel-Call-Id`, `Ostrel-Outcome` (code), `Ostrel-Attempts`, `Deprecation` (if deprecated), `Retry-After` and `RateLimit-Policy`/`RateLimit` (IETF httpapi ratelimit headers draft) on 429/503 [SD], `Preference-Applied` when `Prefer` honoured.

## 24.3 Request-response

`POST /v1/ops/{package}.{Service}/{Method}` — e.g. `POST /v1/ops/acme.orders.v1.Orders/Create`.

- Body: the request message (JSON per proto3 JSON mapping, or binary protobuf). JSON is transcoded to protobuf with the call's revision descriptors; responders always receive protobuf.
- **Sync** (default): the node waits up to `min(attachment deadline, http.max_sync_wait)`. If the call completes, the response is returned ([§24.7](24-edge-http.md)). If `max_sync_wait` elapses first, the node responds `202 Accepted` with `Location` (auto-async, `Preference-Applied` absent) [SD] — long synchronous requests are fragile through proxies.
- **Async**: `Prefer: respond-async` → after admission, `202 Accepted`, `Location: /v1/calls/{call_id}`, `Ostrel-Call-Id`, body `{"callId": "...", "state": "QUEUED"}`.
- Broadcast ops: with `Accept: application/json` the node waits for the call to finish and returns `{"outcome": {...}, "branches": [{"group": "...", "outcome": {...}, "result": {...}}]}`; with `Accept: text/event-stream` it streams `branch` events then `final`.

## 24.4 Call resources

| Method & path | Purpose |
|---|---|
| `GET /v1/calls/{call_id}` | Status JSON (`CallStatus` in JSON form, result included if completed and retained). `Prefer: wait=N` (≤ 60 s) long-polls until state changes or N elapses. |
| `GET /v1/calls/{call_id}/events` | SSE: `progress`, `branch`, `final`; on drain `reconnect`. On (re)connect the current state is sent first. |
| `POST /v1/calls/{call_id}:cancel` | Body `{"reason": "..."}` → 200 with `CallStatus`. |
| `POST /v1/ops/{op}:cancel` | Body `{"idempotencyKey": "...", "reason": "..."}` → 200 with `CallStatus`, 404 if no record in the caller's scope. |

Authorization for call resources: [§17.4](17-cancellation-detach-attach.md) (scope rule) and [§17.2](17-cancellation-detach-attach.md) (cancel).

## 24.5 Request-stream over SSE

`POST /v1/ops/{op}` with `Accept: text/event-stream` on a `REQUEST_STREAM` op:

```
event: accepted
data: {"callId":"c_01J…","deadline":"2026-12-03T10:00:00Z"}

id: 1
event: item
data: {"orderId":"o-1","status":"SHIPPED"}

event: progress
data: {"percent":40}

event: final
data: {"outcome":{"code":"OK","executed":"YES","attempts":1}}
```

- `id` = item seq. SSE resumption (`Last-Event-ID`) is **not** supported (streams cannot resume); a reconnect starts a new call.
- Backpressure: the node grants credits to the responder only as the HTTP response body drains (bounded by `window_items`/`window_bytes`).
- Keepalive comment `: ka` every `sse_keepalive_interval`.
- Drain/interruption: `event: final` with `STREAM_INTERRUPTED` if possible, then close.
- Client disconnect: cancels the call (`CANCELLED/CALLER_DETACHED`, [§16.7](16-streaming.md)).

## 24.6 JSON mapping

- proto3 canonical JSON mapping: lowerCamelCase `json_name` on output; both `json_name` and original field names accepted on input; int64/uint64 as strings; bytes base64; enums by name (numbers accepted on input); well-known types per spec.
- Unknown JSON keys → `REJECTED/INVALID_ARGUMENT` (problem detail lists them) unless `json_unknown_fields: IGNORE`.
- Max JSON nesting depth 64 [SD]; max body `http.max_body_bytes` and op `max_request_bytes` (the smaller applies, measured on the transcoded protobuf for the op limit).
- Declared application errors are rendered as JSON of their message type.

## 24.7 Status code mapping

| Outcome | HTTP |
|---|---|
| `OK` | 200 (body = response JSON/protobuf) |
| `APP_ERROR` | 422 (problem+json with `appError`) [SD] |
| `REJECTED/UNAUTHENTICATED` | 401 (`WWW-Authenticate: Bearer`) |
| `REJECTED/PERMISSION_DENIED` | 403 |
| `REJECTED/INVALID_ARGUMENT` | 400 |
| `REJECTED/NOT_FOUND` | 404 |
| `REJECTED/PAYLOAD_TOO_LARGE` | 413 |
| `REJECTED/UNSUPPORTED` | 415 (unsupported content type) or 400 (exchange pattern not supported on HTTP; `detailCode: PATTERN_UNSUPPORTED`) |
| `REJECTED/POLICY_INVALID` | 503 |
| `THROTTLED` | 429 + `Retry-After` |
| `OVERLOADED` | 503 + `Retry-After` |
| `NO_RESPONDERS` | 503 |
| `UNAVAILABLE` | 503 |
| `RESPONDER_LOST`, `RESPONDER_FAILED` | 502 |
| `DEADLINE_EXCEEDED` | 504 |
| `CANCELLED` | 409 [SD] |
| `IDEMPOTENCY_CONFLICT` | 409 |
| `RESULT_EXPIRED` | 410 |
| `INCOMPLETE` | 502 [SD] (problem+json with a `branches` array of per-branch outcomes/results) |
| `INTERNAL` | 500 |

Error bodies are RFC 9457 `application/problem+json`:

```json
{
  "type": "urn:ostrel:outcome:RESPONDER_LOST",
  "title": "Responder lost",
  "status": 502,
  "detail": "the responder stopped heartbeating",
  "callId": "c_01J…",
  "outcome": { "code": "RESPONDER_LOST", "executed": "UNKNOWN", "detailCode": "", "attempts": 2 },
  "appError": null,
  "retryAfterMs": null
}
```

## 24.8 Visibility labels and servability

- Ops declare `expose` labels (default `["internal"]`). A listener serves the labels in its `expose` list.
- A call arriving on a listener for an op whose effective `expose` shares no label with the listener → `REJECTED/NOT_FOUND`.
- Listener capability matrix: `grpc` supports all exchange patterns and both dispatch modes; `http` supports `REQUEST_RESPONSE` (unicast & broadcast) and `REQUEST_STREAM`.
- **Servability rule** (registry, [§9.5](09-registry.md) step 8): for each label in an op's `expose`, at least one listener serving that label MUST support the op's exchange pattern; otherwise the push is rejected (`NOT_SERVABLE`). Labels not served by any listener → rejected [SD].

## 24.9 CORS

Disabled by default. A listener MAY set `http.cors: {allowed_origins: [...], max_age: ...}` [SD] for browser callers of the public API.
