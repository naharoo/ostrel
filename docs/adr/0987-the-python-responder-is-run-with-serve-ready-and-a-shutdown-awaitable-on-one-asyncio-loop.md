# 0987. The Python responder is run with Serve, Ready and a shutdown awaitable on one asyncio loop

- Status: Accepted
- Date: 2026-12-20

## Context

Rust runs the session with `select!` over its sources and takes a shutdown future. Python has no `select!`, and a responder must reconnect, drain, re-authenticate and heartbeat from one thread.

## Decision

`Serve` is a builder (`and_serve`, `group`, `only`, `capacity`, `drain_timeout`, `label`, `responder_label`, `ready`, `run`, `run_until`). Nothing is checked until it runs; a registration fault is a `ServeError` before any connection. The session loop waits on tasks (frame, finished result, heartbeat tick, progress wake, shutdown) and on timers made each turn from the injected `Time`, and cancels and joins every one it made when it ends. `Ready.wait` completes once, or raises the `ServeError` that ended the responder, or `STOPPED_BEFORE_READY`. A session that breaks is reopened after the sdk backoff and resumed. An `UNAUTHENTICATED` end renews the token once; a second within 60 seconds ends the responder. The session-open bound doubles from its start to its cap with each unanswered attempt. Decisions taken without the maintainer: the licence allow list gained PSF-2.0 (`typing_extensions`, pulled in by `opentelemetry-api`); a trace context that fails to parse carries no `tracestate`; baggage member properties are dropped and the received header text is kept when the baggage is unchanged.

## Consequences

A program awaits `Ready.wait` before relying on being served, and passes `asyncio.Event.wait()` or any awaitable as the shutdown. Because the loop always awaits what it cancels, a handler that ignores cancellation delays the end of the session by its own length.
