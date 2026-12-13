# 0303. The edge parses the path of a request itself and decodes it once

- Status: Accepted
- Date: 2026-12-13

## Context

An op id contains `/` (`acme.orders.v1.Orders/Create`) and both cancel forms put `:cancel` inside the last segment (`.../Create:cancel`, `/v1/calls/{id}:cancel`). No path template says that, and a catch-all with a template makes `Create:cancel` an op. Browsers and clients disagree on whether `/` and `:` in a path are sent encoded.

## Decision

1. The edge answers every request through one fallback handler and reads the route itself: `/v1/ops/<op>` calls, `/v1/ops/<op>:cancel` cancels by key, `/v1/calls/<id>` reads, `/v1/calls/<id>/events` follows and `/v1/calls/<id>:cancel` cancels. `:cancel` is a suffix of the whole path only; a `:cancel` anywhere else is part of a name.
2. The path is **percent-decoded once, whole, before it is read**. An encoded `/` or `:` is the character it stands for, so `Orders%2FCreate%3Acancel` and `Orders/Create:cancel` are one route. A second level of encoding (`%252F`) stays literal, is no op id and ends as an unknown op.
3. A name that is empty or ends in `/`, a path outside `/v1/ops/` and `/v1/calls/`, and a path that is not UTF-8 once decoded are `404`. A route that does not take the method is `405` with the one `Allow` method.
4. A method named `cancel` of a service is called, not cancelled: only the `:cancel` suffix cancels.

## Consequences

Every spelling a client may use reaches one route and no op can be confused with a cancel. The cost is that the edge does not use axum's own routing.
