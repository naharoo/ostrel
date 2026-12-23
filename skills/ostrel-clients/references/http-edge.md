# Calling without an SDK: the HTTP + SSE edge

Browsers, curl, scripts and anything that speaks HTTP can call ops through an HTTP listener. It is a **Caller-only** edge: Responders always use an SDK over gRPC. For the normative text fetch `docs/spec/24-edge-http.md` and `docs/guide/connecting.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

## Contents

- [What the edge supports](#what-the-edge-supports)
- [Authentication](#authentication)
- [Request-response](#request-response)
- [Async calls and call resources](#async-calls-and-call-resources)
- [Request headers](#request-headers)
- [Response headers and status codes](#response-headers-and-status-codes)
- [Broadcast over HTTP](#broadcast-over-http)
- [Request-stream over SSE](#request-stream-over-sse)
- [JSON mapping](#json-mapping)
- [Errors: problem+json](#errors-problemjson)
- [Visibility and CORS](#visibility-and-cors)
- [Worked examples](#worked-examples)

## What the edge supports

All paths are under `/v1`. Supported: request-response (unicast and Broadcast) and request-stream. **Refused:** stream-request and channel (an op where the Caller sends items) answer `400` with detail code `PATTERN_UNSUPPORTED`: use an SDK. An op is reachable on a listener only if its `expose` labels meet the listener's own `expose` list; otherwise `404` (`REJECTED/NOT_FOUND`). Ask the operator for the listener's base URL and which labels it serves: an internal-only op simply does not exist on the public listener.

## Authentication

The listener's `require_client_auth` decides:

| Listener | `Authorization` | User identity |
|---|---|---|
| `require_client_auth: true` | `Bearer <client access token>` (from the token endpoint, as an SDK would get it) | optional `Ostrel-On-Behalf-Of: Bearer <user JWT>` |
| `require_client_auth: false` (typical for a browser-facing listener) | `Bearer <user JWT>` (required where the listener accepts user auth); the client is anonymous | none (the `Authorization` token is the user's) |

A request with no usable token is `401` (with `WWW-Authenticate: Bearer`) before anything else is judged. Tokens are the user's credentials: never write one into code, logs or answers; read it from the environment. An `Ostrel-On-Behalf-Of` that is not exactly one `Bearer <token>` on a client-auth listener is `400`. Sending a header twice where a call takes one value (`Authorization` and `Content-Type` included) is `400`.

## Request-response

`POST /v1/ops/{package}.{Service}/{Method}` with the request message as JSON (proto3 JSON mapping) or binary protobuf.

```sh
curl -X POST https://api.acme.com/v1/ops/acme.orders.v1.Orders/Create \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -H 'Idempotency-Key: o-42' \
  -d '{"orderId": "o-42", "tenantId": "t-1", "items": [{"sku": "s-1", "quantity": 2}]}'
```

The default is **synchronous**: the edge waits up to `min(the call's deadline, http.max_sync_wait)` (60 s by default). If the call completes, the answer is the response; if `max_sync_wait` elapses first the edge answers `202 Accepted` with `Location: /v1/calls/{call_id}`, so a client for long calls must follow `Location`. JSON is transcoded to protobuf against the op's contract (Responders always receive protobuf); the same request over gRPC or HTTP hashes alike and attaches to the same call.

## Async calls and call resources

`Prefer: respond-async` makes the edge answer after admission: `202 Accepted`, `Location: /v1/calls/{call_id}`, `Ostrel-Call-Id`, body `{"callId": "...", "state": "QUEUED"}`.

| Method and path | Purpose |
|---|---|
| `GET /v1/calls/{call_id}` | status JSON; the result is included if the call completed and is retained. `Prefer: wait=N` (N at most 60) long-polls until the state changes or N seconds elapse. Always `200` when the call exists (the outcome is data in the body and in `Ostrel-Outcome`); `404` if unknown, not exposed on this listener or not yours |
| `GET /v1/calls/{call_id}/events` | SSE: `progress`, `branch`, `final` events (and `accepted` first for a running call; `reconnect` carrying `{"callId": "..."}` when the node drains: open `/events` again and the call is where it was). On (re)connect the current state is sent first; an ended call is sent its `final` and the stream closes (`RESULT_EXPIRED` where its result is no longer kept) |
| `POST /v1/calls/{call_id}:cancel` | body `{"reason": "..."}`; `200` with the status |
| `POST /v1/ops/{op}:cancel` | cancel **by idempotency key**: body `{"idempotencyKey": "...", "reason": "..."}`; `200` with the status, `404` if no record in the caller's scope. `{op}` is the full op id path (`acme.orders.v1.Orders/Export`) |

The data of every SSE event is JSON whatever the request's content type was. `: ka` keepalive comments arrive every `sse_keepalive_interval`. A user holds a limited number of open event streams per node (`http.max_event_streams_per_user`); the next request is `429`. Results and declared errors are decoded with the revision the call ran under.

## Request headers

All optional:

| Header | Meaning |
|---|---|
| `Content-Type` | `application/json` (default) or `application/x-protobuf`; `charset=utf-8` accepted; others are `415` |
| `Accept` | `application/json`, `application/x-protobuf`, `text/event-stream`; best by quality; none or a wildcard follows the request's content type; unmeetable is `406` |
| `Idempotency-Key` | the key for `key_header` ops; ignored on an op whose key is a request field |
| `Ostrel-Timeout` | duration (`30s`, `1h30m`); tighten only |
| `Ostrel-Wait-For-Responder` | duration; tighten only |
| `Ostrel-Max-Attempts` | integer; tighten only |
| `Ostrel-Target-Group` | `TARGETED` ops only |
| `Ostrel-On-Behalf-Of` | `Bearer <user JWT>`, on client-auth listeners |
| `Prefer` | `respond-async`; `wait=<seconds>` on `GET /v1/calls/{id}` |
| `traceparent`, `tracestate`, `baggage` | W3C trace context |
| allowed metadata prefixes | custom metadata, e.g. `X-Ostrel-Meta-Region` |

Looser values than the contract allows are clamped silently to the contract: a Caller can only tighten.

## Response headers and status codes

Headers: `Ostrel-Call-Id`, `Ostrel-Outcome` (the code), `Ostrel-Attempts`, `Deprecation: true` (deprecated op), `Retry-After` on `429` / `503`, `RateLimit-Policy` / `RateLimit` on a `429` a quota refused (the quota's name in double quotes), `Preference-Applied` when `Prefer` was honoured (the applied wait is capped at 60 s), `Location` on `202`.

| Outcome | HTTP |
|---|---|
| `OK` | 200 (the response) |
| `APP_ERROR` (a declared error) | 422 problem+json with `appError` |
| `REJECTED/UNAUTHENTICATED` | 401 |
| `REJECTED/PERMISSION_DENIED` | 403 |
| `REJECTED/INVALID_ARGUMENT` | 400 |
| `REJECTED/NOT_FOUND` | 404 |
| `REJECTED/PAYLOAD_TOO_LARGE` | 413 |
| `REJECTED/UNSUPPORTED` | 415 (content type), 400 (`PATTERN_UNSUPPORTED`), 406 (`ACCEPT_UNSUPPORTED`), 405 (`METHOD_NOT_ALLOWED`) |
| `REJECTED/POLICY_INVALID` | 503 |
| `THROTTLED` | 429 + `Retry-After` |
| `OVERLOADED`, `NO_RESPONDERS`, `UNAVAILABLE` | 503 (`Retry-After` on `OVERLOADED`) |
| `RESPONDER_LOST`, `RESPONDER_FAILED`, `INCOMPLETE` | 502 |
| `DEADLINE_EXCEEDED` | 504 |
| `CANCELLED`, `IDEMPOTENCY_CONFLICT` | 409 |
| `RESULT_EXPIRED` | 410 |
| `INTERNAL` | 500 |
| `STREAM_INTERRUPTED` | no status: it is the `outcome` of the SSE `final` event |

`executed` appears in the problem document's `outcome` and decides whether a repeat is safe: `YES`, `NO`, `UNKNOWN`.

## Broadcast over HTTP

A Broadcast op answers one document with `Accept: application/json`: `{"outcome": {...}, "branches": [{"group": "...", "outcome": {...}, "result": {...}}]}`; protobuf `ostrel.gateway.v1.Final` with `Accept: application/x-protobuf`; `branch` events then `final` with `Accept: text/event-stream`. A Broadcast that outlasts `max_sync_wait` is answered `202` like any call. An `INCOMPLETE` Broadcast is `502` problem+json with a `branches` array.

## Request-stream over SSE

`POST /v1/ops/{op}` with `Accept: text/event-stream` on a request-stream op (calling it without that is `406`):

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

Backpressure: credits are granted to the Responder only as the response body drains. **No resumption**: `Last-Event-ID` is not supported, a stream cannot be followed from another request, a client that disconnects cancels the call, and a draining node ends the body with `final` and `STREAM_INTERRUPTED` (never `reconnect`): a new call starts a new stream. The `final` event carries the outcome alone; items arrive as `item` events.

## JSON mapping

The proto3 canonical JSON mapping: lowerCamelCase field names on output (`json_name`); on input both `json_name` and the original field names are accepted; `int64` / `uint64` are strings; bytes are base64; enums are names (numbers accepted on input). Unknown JSON keys are `REJECTED/INVALID_ARGUMENT` listing them, unless the op sets `json_unknown_fields: IGNORE`. Nesting depth is at most 64; the body is bounded by `http.max_body_bytes` and the op's `max_request_bytes` (the smaller applies). An empty body is the empty message. Declared errors render as JSON of their message type.

## Errors: problem+json

Failures are RFC 9457 `application/problem+json`:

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

Retry rules for a script: do not retry `4xx` except `429` (wait `Retry-After`); retry `503` and `502` only when `executed` is `NO`. On `UNKNOWN` (for example `RESPONDER_LOST`, a `502`) a repeat with the same `Idempotency-Key` is not safe either: the dedup record is deleted after `RESPONDER_LOST`, `RESPONDER_FAILED` and `INTERNAL`, and released after `DEADLINE_EXCEEDED` or `CANCELLED` once the attempt stops (unless a late result lands), so the Handler can run again; repeat only if the Handler is idempotent itself, otherwise read the state of the work instead. The `Idempotency-Key` header is ignored on an op whose key is a request field.

## Visibility and CORS

An op reaches a listener only through its `expose` labels. For browsers, the operator enables CORS on the listener (`http.cors: {allowed_origins: [...], max_age: ...}`): a preflight `OPTIONS` is answered `204` before authentication; `Access-Control-Allow-Credentials` is **never** sent (no cookies exist on the data plane: a user token travels in `Authorization`); `Access-Control-Expose-Headers` lists `Ostrel-Call-Id`, `Ostrel-Outcome`, `Ostrel-Attempts`, `Location`, `Retry-After`, `RateLimit`, `RateLimit-Policy`, `Deprecation`, `Preference-Applied`; origins match exactly or by a literal `*`; a preflight's `Access-Control-Allow-Headers` echoes the headers it asks for, filtered against the edge's request-header set, so `Idempotency-Key` and `Prefer` are allowed along with `Authorization`. Without a `cors` block a browser's cross-origin call fails; that is configuration the operator owns (see `ostrel-ops`). A browser call is `fetch` with `Authorization: Bearer <user JWT>`; follow progress with `fetch` streaming of `/events` (the native `EventSource` cannot set an `Authorization` header).

## Worked examples

Async long call, follow progress over SSE, then cancel by idempotency key (this needs an op with a dedup record: `Export` must declare `idempotency: { key_header: true }`, otherwise there is no record and the cancel answers `404`; `$BASE` = the listener URL, `$TOKEN` = the user's token from the environment):

```sh
# 1. start it without waiting
curl -sS -i -X POST "$BASE/v1/ops/acme.orders.v1.Orders/Export" \
  -H "Authorization: Bearer $TOKEN" -H 'Prefer: respond-async' -H 'Idempotency-Key: export-2026-12' \
  -H 'Content-Type: application/json' -d '{}'
# → 202 Accepted, Location: /v1/calls/c_01J…, body {"callId":"c_01J…","state":"QUEUED"}

# 2. follow progress until the final event (-N: do not buffer)
curl -sS -N -H "Authorization: Bearer $TOKEN" "$BASE/v1/calls/c_01J…/events"
# event: progress / data: {"percent":40}
# event: final    / data: {"outcome":{"code":"OK",...}}

# 3. or long-poll the status
curl -sS -H "Authorization: Bearer $TOKEN" -H 'Prefer: wait=30' "$BASE/v1/calls/c_01J…"

# 4. cancel by call id
curl -sS -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"reason": "user aborted"}' "$BASE/v1/calls/c_01J…:cancel"

# 5. or cancel by the idempotency key you sent, without the call id
curl -sS -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"idempotencyKey": "export-2026-12", "reason": "user aborted"}' \
  "$BASE/v1/ops/acme.orders.v1.Orders/Export:cancel"
```

A tightened sync call: `-H 'Ostrel-Timeout: 5s' -H 'Ostrel-Max-Attempts: 1'`. A request-stream: `curl -N -X POST -H 'Accept: text/event-stream' -H "Authorization: Bearer $TOKEN" -d '{"orderId":"o-1"}' "$BASE/v1/ops/acme.orders.v1.Feed/Watch"`.
