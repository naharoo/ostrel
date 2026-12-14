# 0366. Admin API answers are camelCase, and a list is `items` and `next`

- Status: Accepted
- Date: 2026-12-14

## Context

[§29.1](../spec/29-control-plane.md) gives no JSON shapes, and `ostrel ctl` and the UI read them.

## Decision

Members are camelCase, as the HTTP edge's documents are. A list answers `{"items": [...], "next": "..."}`, with `next` absent on the last page. A time is a number of microseconds since the Unix epoch in a member ending `UnixUs`. A call state and an outcome code are the upper-case names of the wire, and `NON_TERMINAL` is accepted by the `state` filter alone. Errors stay problem+json. [§29.1](../spec/29-control-plane.md) records the shapes of the routes built, marked `[SD]`.

## Consequences

A client can rely on the shapes while the API grows; a member is added, never renamed. A shape that changes needs an ADR that amends this one.
