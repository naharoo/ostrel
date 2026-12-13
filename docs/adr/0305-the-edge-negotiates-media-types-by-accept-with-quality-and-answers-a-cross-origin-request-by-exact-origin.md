# 0305. The edge negotiates media types by `Accept` with quality, and answers a cross-origin request by exact origin

- Status: Accepted
- Date: 2026-12-13

## Context

[§24.2](../spec/24-edge-http.md) and [ADR 0296](0296-an-unsupported-content-type-is-415-and-an-unsupported-pattern-400-by-detail-code.md) fix the status of an unsupported content type and of an `Accept` that cannot be met, but not what `Accept` means when it lists several types, a wildcard or a quality, nor what a request with none is answered in.

## Decision

1. `Content-Type`: `application/json` is JSON; `application/x-protobuf` and `application/protobuf` are protobuf; names are case-insensitive; a missing or empty value is JSON; a `charset` other than `utf-8` (any case, quoted or not, and every `charset` parameter present) is `CONTENT_TYPE_UNSUPPORTED`.
2. `Accept`: the types listed that the edge writes (`application/json`, the two protobuf names, `text/event-stream`) are ordered by quality and then by position; a type of quality 0, or of a quality that is not a number from 0 to 1, is not acceptable; `*/*` and `application/*` stand for the form of the request. **A missing `Accept` follows the request**: JSON is answered in JSON and protobuf in protobuf. Nothing acceptable is `ACCEPT_UNSUPPORTED`.
3. A caller lists the `streams` capability by asking for `text/event-stream`. A streaming op called without it is refused by the admission as it refuses a gRPC caller that lists none, and **the edge tells that refusal as `ACCEPT_UNSUPPORTED`** (406), so a `REQUEST_STREAM` op needs no exchange pattern read ahead of the admission.
4. An `UNSUPPORTED` rejection with no detail code is `400`; a `REJECTED` with no reason is `500`.
5. Cross-origin: an origin is allowed by exact match with `allowed_origins` and a literal `*` allows every origin and is answered `*`; a preflight is an `OPTIONS` with `Origin` and `Access-Control-Request-Method`, is answered `204` with `Allow-Methods: GET, POST, OPTIONS`, the filtered `Allow-Headers`, `Max-Age` where configured and `Vary: Origin, Access-Control-Request-Headers`, and one from an origin nobody allowed is answered `204` with no permission. A request header may be asked for if [§24.2](../spec/24-edge-http.md) names it or a `metadata.allowed_prefixes` prefix starts it.

## Consequences

Browsers and `curl` get the answers they expect, and a streaming op cannot be called by a client that cannot read a stream. A listener without `http.cors` answers no preflight and treats `OPTIONS` as any other request.

## Amendment (2026-12-13, the review of stage 2 of M5a)

1. **A header a call takes once is read once, in one place.** `Content-Type` sent twice is `400`, not read as its first value, and so is `Authorization` ([ADR 0304](0304-a-caller-is-identified-before-the-content-type-and-the-text-of-a-credential-refusal-is-the-carriers.md)); the option and trace headers already were. All of them are read through `request_headers::once`. A doubled `Content-Type` is judged after the caller is identified, so an unauthenticated caller still learns nothing.
2. **`Accept` is a list**, so several `Accept` lines are read as one list and are not refused.
