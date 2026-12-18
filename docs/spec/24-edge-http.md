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
| `Content-Type` | `application/json` (default) or `application/x-protobuf` (also accepted: `application/protobuf`). A missing value means JSON; `charset=utf-8` is accepted and any other charset is refused as an unsupported content type [SD] ([ADR 0296](../adr/0296-an-unsupported-content-type-is-415-and-an-unsupported-pattern-400-by-detail-code.md)) |
| `Accept` | `application/json`, `application/x-protobuf`, `text/event-stream`; the best by quality then position is answered, a missing `Accept` or a wildcard follows the request's content type [SD] ([ADR 0305](../adr/0305-the-edge-negotiates-media-types-by-accept-with-quality-and-answers-a-cross-origin-request-by-exact-origin.md)) |
| `Idempotency-Key` | key for `key_header` ops; on an op whose key is a request field it is ignored, as on gRPC ([§14.2](14-idempotency-dedup.md), [ADR 0292](../adr/0292-an-idempotency-key-header-on-a-key-field-op-is-ignored-on-the-http-edge-as-on-grpc.md)) |
| `Ostrel-Timeout` | duration ([§7.4](07-configuration.md) grammar, e.g. `30s`), tighten only |
| `Ostrel-Wait-For-Responder` | duration ([§7.4](07-configuration.md) grammar), tighten only |
| `Ostrel-Max-Attempts` | integer, tighten only |
| `Ostrel-Target-Group` | TARGETED only |
| `Prefer` | `respond-async` → async mode; `wait=<seconds>` for long-poll GETs (RFC 7240) |
| `traceparent`, `tracestate`, `baggage` | W3C trace context |
| `<allowed prefix>*` | custom metadata ([§23.3](23-edge-grpc.md) rule 5), e.g. `X-Ostrel-Meta-Region` |

On a listener with `require_client_auth: false`, `Authorization` carries the user JWT whatever its issuer; a client access token is not told apart from it [SD] ([ADR 0297](../adr/0297-authorization-without-client-auth-carries-the-user-token-and-dedup-parity-is-pinned-with-client-auth.md)). Authentication is judged before the content type, so a request with no token is `401` whatever its content type [SD], and a refusal of a credential names the `authorization` *header* [SD] ([ADR 0304](../adr/0304-a-caller-is-identified-before-the-content-type-and-the-text-of-a-credential-refusal-is-the-carriers.md)). On such a listener `Ostrel-On-Behalf-Of` is not read, whatever it holds [SD]. On a listener that requires client auth an `Ostrel-On-Behalf-Of` that is not exactly one `Bearer <token>` is `400` on every route, and is never read as no user [SD] ([ADR 0311](../adr/0311-a-credential-header-the-caller-got-wrong-refuses-the-request-on-every-route.md)). A header that is sent twice where a call takes one value (`Authorization` and `Content-Type` included) is `400`; `Accept` is a list, and its lines are read as one [SD] ([ADR 0312](../adr/0312-a-header-a-call-takes-once-is-read-once-and-accept-is-a-list.md)).

Response headers: `Ostrel-Call-Id`, `Ostrel-Outcome` (code), `Ostrel-Attempts`, `Deprecation` (if deprecated), `Retry-After` on 429/503, and `RateLimit-Policy`/`RateLimit` (IETF httpapi ratelimit headers draft, version 12) on a 429 that a quota refused [SD]: the policy is `"<quota>";q=<limit>;w=<seconds>` and the reset is `"<quota>";a=0;w=<Retry-After seconds>`, each `<quota>` being the quota's name in double quotes, a concurrency quota has no `w` in its policy, and a window is told in whole seconds rounded up, as 1 where it is shorter; an answer that names no quota, a 503 included, carries neither ([ADR 0643](../adr/0643-a-throttled-call-names-its-quota-and-the-http-edge-tells-the-ratelimit-fields-from-it.md)), `Preference-Applied` when `Prefer` honoured. `Preference-Applied` carries what was applied, the wait after its cap of sixty seconds, and `Deprecation` is `true` [SD] ([ADR 0318](../adr/0318-the-call-answers-name-the-wait-they-applied-and-the-deprecation-of-the-op.md)). Every `Prefer` line is read as one list [SD] ([ADR 0319](../adr/0319-prefer-is-read-as-one-list-and-a-wait-ends-when-the-call-changes-state.md)).

## 24.3 Request-response

`POST /v1/ops/{package}.{Service}/{Method}` — e.g. `POST /v1/ops/acme.orders.v1.Orders/Create`.

- Body: the request message (JSON per proto3 JSON mapping, or binary protobuf). JSON is transcoded to protobuf with the call's revision descriptors, inside the admission and against the revision it resolves, so the same request hashes alike on both edges [SD] ([ADR 0302](../adr/0302-a-json-request-is-transcoded-inside-the-admission-against-the-revision-it-resolves.md)); responders always receive protobuf. The path is read by the edge, percent-decoded once, whole: an encoded `/` or `:` is the character it stands for, and only a trailing `:cancel` cancels [SD] ([ADR 0303](../adr/0303-the-edge-parses-the-path-itself-and-decodes-it-once.md)).
- **Sync** (default): the node waits up to `min(attachment deadline, http.max_sync_wait)`. If the call completes, the response is returned ([§24.7](24-edge-http.md)). If `max_sync_wait` elapses first, the node responds `202 Accepted` with `Location` (auto-async, `Preference-Applied` absent) [SD] — long synchronous requests are fragile through proxies.
- **Async**: `Prefer: respond-async` → after admission, `202 Accepted`, `Location: /v1/calls/{call_id}`, `Ostrel-Call-Id`, body `{"callId": "...", "state": "QUEUED"}`.
- Broadcast ops: `http.max_sync_wait` bounds this wait as it bounds every synchronous answer, and a Broadcast that outlasts it is answered `202 Accepted` with `Location` [SD] ([ADR 0351](../adr/0351-max-sync-wait-bounds-every-synchronous-answer-a-broadcast-answered-in-json-included.md)); within it, with `Accept: application/json` the node waits for the call to finish and returns `{"outcome": {...}, "branches": [{"group": "...", "outcome": {...}, "result": {...}}]}`; with `Accept: application/x-protobuf` the body is `ostrel.gateway.v1.Final` [SD] ([ADR 0294](../adr/0294-the-protobuf-form-of-a-broadcast-response-is-the-gateway-final-message.md)); with `Accept: text/event-stream` it streams `branch` events then `final`.

## 24.4 Call resources

| Method & path | Purpose |
|---|---|
| `GET /v1/calls/{call_id}` | Status JSON (`CallStatus` in JSON form, result included if completed and retained). `Prefer: wait=N` (≤ 60 s) long-polls until state changes or N elapses. |
| `GET /v1/calls/{call_id}/events` | SSE: `progress`, `branch`, `final`; on drain `reconnect` carrying `{"callId": "..."}`. On (re)connect the current state is sent first. |
| `POST /v1/calls/{call_id}:cancel` | Body `{"reason": "..."}` → 200 with `CallStatus`. |
| `POST /v1/ops/{op}:cancel` | Body `{"idempotencyKey": "...", "reason": "..."}` → 200 with `CallStatus`, 404 if no record in the caller's scope. |

The status of `GET /v1/calls/{call_id}` is `200` whenever the call resource exists, and the outcome is data in the body and in `Ostrel-Outcome`; a call that is unknown, not exposed on the listener or not visible to the party is `404`. The result and a declared error are decoded to JSON with the revision the call ran under, and with `Accept: application/x-protobuf` the body is a binary `CallStatus` [SD] ([ADR 0293](../adr/0293-the-result-of-a-call-resource-is-decoded-and-a-found-call-is-always-http-200.md)).

A result or a declared error that the node cannot tell in the revision its call ran under is `500 INTERNAL`, never a `200` without it [SD] ([ADR 0317](../adr/0317-a-result-the-node-cannot-tell-is-internal-and-never-a-result-left-out.md)); that is the only case of a call resource that exists answered otherwise than `200`: a status that decodes nothing, the protobuf form and a cancel that took effect among them, is `200` whether or not its revision can be read, without `Deprecation` when it cannot [SD] ([ADR 0325](../adr/0325-a-status-of-a-call-needs-its-revision-only-where-it-tells-a-result-or-a-declared-error.md)). A `Prefer: wait` ends when the call's state or cancel flag differs from the first read, and a progress report alone does not end it [SD] ([ADR 0319](../adr/0319-prefer-is-read-as-one-list-and-a-wait-ends-when-the-call-changes-state.md)). A `202` after `max_sync_wait` has no `state` in its body, and a protobuf caller is sent a `CallStatus` [SD] ([ADR 0318](../adr/0318-the-call-answers-name-the-wait-they-applied-and-the-deprecation-of-the-op.md)).

The data of every SSE event is JSON whatever the request was, and told in the revision the call ran under [SD] ([ADR 0329](../adr/0329-an-event-stream-carries-json-whatever-the-request-was-and-is-framed-from-the-conversation-of-the-core.md)). A call that has ended is sent its `final` event (`RESULT_EXPIRED` where its result is no longer kept) and the stream closes; a call that is still going is sent `accepted` first; one that is unknown or not visible is `404` [SD] ([ADR 0330](../adr/0330-an-ended-call-is-followed-as-its-current-state-and-a-call-that-cannot-be-attached-is-answered-as-attach-answers-it.md)). A user holds at most `http.max_event_streams_per_user` event streams open on a listener of one node, and the next request for one is `429` `THROTTLED` before its call is looked at or admitted [SD] ([ADR 0590](../adr/0590-a-user-holds-a-capped-number-of-event-streams-per-node-and-a-request-body-has-a-time-bound-of-its-own.md)). `: ka` is sent every `sse_keepalive_interval` ([ADR 0331](../adr/0331-an-event-stream-keeps-alive-on-its-own-announced-wait-and-reports-a-dropped-body-without-deciding-what-it-means.md)).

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
- Drain/interruption: after `node.stream_drain_grace` the call ends `STREAM_INTERRUPTED` and the body ends with `event: final` carrying it, after the items flushed in the grace; never `reconnect` [SD] ([ADR 0346](../adr/0346-a-draining-node-ends-an-sse-request-stream-with-an-interrupted-final-and-an-event-stream-with-reconnect.md)).
- Client disconnect: cancels the call (`CANCELLED/CALLER_DETACHED`, [§16.7](16-streaming.md)), unless the node is draining when the body is found dropped: the drain, not the caller, ended it [SD] ([ADR 0340](../adr/0340-a-caller-found-gone-while-the-node-drains-is-not-a-departure-and-each-listener-says-so.md), [ADR 0342](../adr/0342-a-departure-is-one-rule-on-both-edges-and-a-write-that-finds-the-caller-gone-is-one-too.md)).
- The `final` event of a request-stream tells the outcome alone: what the call produced was sent as `item` events [SD] ([ADR 0338](../adr/0338-a-request-stream-over-sse-grants-an-item-back-to-the-responder-when-the-body-is-polled-past-it.md)). An item the revision cannot tell ends the stream with `final` and an `INTERNAL` outcome [SD] ([ADR 0338](../adr/0338-a-request-stream-over-sse-grants-an-item-back-to-the-responder-when-the-body-is-polled-past-it.md), [ADR 0339](../adr/0339-an-item-the-revision-cannot-tell-ends-the-stream-with-an-internal-final-and-cancels-the-call.md), [ADR 0344](../adr/0344-an-item-the-node-cannot-tell-ends-the-call-interrupted-and-not-as-the-departure-of-its-caller.md)). The call itself ends `STREAM_INTERRUPTED`, not as a departure of the client [SD] ([ADR 0344](../adr/0344-an-item-the-node-cannot-tell-ends-the-call-interrupted-and-not-as-the-departure-of-its-caller.md)).

## 24.6 JSON mapping

- proto3 canonical JSON mapping: lowerCamelCase `json_name` on output; both `json_name` and original field names accepted on input; int64/uint64 as strings; bytes base64; enums by name (numbers accepted on input); well-known types per spec.
- Unknown JSON keys → `REJECTED/INVALID_ARGUMENT` (problem detail lists them) unless `json_unknown_fields: IGNORE`.
- Max JSON nesting depth 64, counted over the brackets before anything reads the document [SD] ([ADR 0307](../adr/0307-the-json-nesting-is-bounded-by-a-bracket-scan-and-unknown-keys-are-listed-with-their-paths.md)); max body `http.max_body_bytes` and op `max_request_bytes` (the smaller applies, measured on the transcoded protobuf for the op limit).
- An empty body is the empty message in JSON as it is in protobuf, so one call with no body hashes alike in both forms [SD] ([ADR 0309](../adr/0309-an-empty-body-is-the-empty-message-in-json-as-it-is-in-protobuf.md)). A body the connection dropped before its end, or one still arriving after `http.body_read_timeout`, is `REJECTED/INVALID_ARGUMENT`, and only a body over the limit is `PAYLOAD_TOO_LARGE` [SD] ([ADR 0590](../adr/0590-a-user-holds-a-capped-number-of-event-streams-per-node-and-a-request-body-has-a-time-bound-of-its-own.md)).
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
| `REJECTED/UNSUPPORTED` | 415 (unsupported content type; `detailCode: CONTENT_TYPE_UNSUPPORTED`) or 400 (exchange pattern not supported on HTTP; `detailCode: PATTERN_UNSUPPORTED`); the detail codes [SD] ([ADR 0296](../adr/0296-an-unsupported-content-type-is-415-and-an-unsupported-pattern-400-by-detail-code.md)) |
| `REJECTED/UNSUPPORTED` with `detailCode: ACCEPT_UNSUPPORTED`: an `Accept` that cannot be met, also a `REQUEST_STREAM` op called without `Accept: text/event-stream` | 406 [SD] |
| `REJECTED/UNSUPPORTED` with `detailCode: METHOD_NOT_ALLOWED`: a route that does not take the method, answered with `Allow` | 405 [SD] |
| `REJECTED/INCOMPATIBLE_CONTRACT`, `REJECTED/SDK_UNSUPPORTED` | 502 [SD] (neither is produced by a call made over HTTP) |
| `STREAM_INTERRUPTED` | none: it reaches an HTTP caller as the `outcome` of an SSE `final` event, and in the `CallStatus` that `POST /v1/calls/{call_id}:cancel` of a call that streams answers with `200`, since a stream is otherwise not readable through `/v1/calls` [SD] ([ADR 0337](../adr/0337-a-call-of-an-op-that-streams-is-refused-to-an-attach-and-a-status-read-in-the-core.md)) |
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

An `UNSUPPORTED` rejection with no detail code is `400` [SD]. One mapping, from the outcome, serves every rejection and every outcome [SD] ([ADR 0306](../adr/0306-every-outcome-is-told-to-an-http-caller-by-one-status-mapping.md)). The detail code of a rejection decides between the rows of `REJECTED/UNSUPPORTED` [SD] ([ADR 0296](../adr/0296-an-unsupported-content-type-is-415-and-an-unsupported-pattern-400-by-detail-code.md)).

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

Disabled by default. A listener MAY set `http.cors: {allowed_origins: [...], max_age: ...}` [SD] for browser callers of the public API. [SD] ([ADR 0295](../adr/0295-cors-never-allows-credentials-exposes-the-ostrel-headers-and-answers-a-preflight-before-authentication.md)):

- `Access-Control-Allow-Credentials` is never sent and no key enables it: the data plane has no cookies, and a user token in `Authorization` needs only `Access-Control-Allow-Headers`.
- `Access-Control-Expose-Headers` lists `Ostrel-Call-Id`, `Ostrel-Outcome`, `Ostrel-Attempts`, `Location`, `Retry-After`, `RateLimit`, `RateLimit-Policy`, `Deprecation`, `Preference-Applied`.
- `Access-Control-Allow-Headers` echoes `Access-Control-Request-Headers` filtered against the request headers of [§24.2](24-edge-http.md) and the headers `metadata.allowed_prefixes` allows.
- An origin is allowed by exact match or by a literal `*`; a preflight is answered `204` with `Allow-Methods: GET, POST, OPTIONS` [SD] ([ADR 0305](../adr/0305-the-edge-negotiates-media-types-by-accept-with-quality-and-answers-a-cross-origin-request-by-exact-origin.md)).
- A preflight `OPTIONS` is answered before authentication. Every response of a listener with CORS carries `Vary: Origin`.
