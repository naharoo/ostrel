# 0328. The waits of an HTTP request announce themselves under the label of their call

- Status: Accepted
- Date: 2026-12-14

## Context

The waits of the gateway's streams announce when they sleep, under a label and the id of their call, so that a
scenario on a manual clock orders its move of the clock on "it is asleep" and not on elapsed time
([ADR 0323](0323-the-scenarios-of-the-http-edge-hold-their-calls-and-wait-on-the-real-clock-only-for-a-bound.md)
could not do that for HTTP). The synchronous wait of an accepted call, the long poll of a call resource and the
reads between them announced nothing, and the keepalives, the drain grace and the timing of the server-sent events
of the next work package are all waits.

## Decision

`http_waits` hands the HTTP edge two waits that announce as `edge_waits` does, and only where a node announces
instances (the `test-clock` build): `http-hold:<call id>`, which ends what a request waits for at a bound
(`max_sync_wait`, `Prefer: wait`), and `http-poll:<call id>`, the read of a call again between the pushes that
wake it. A scenario waits for them with `until_asleep` and moves the clock; a node that announces nothing makes
none of them. The labels are constants of `ostrel-core`'s `armed_waits`, beside those of the gateway.

## Consequences

- The next work package builds its waits on the same seam, and a scenario of it orders on a condition.
- The acceptance scenarios of stage 4 keep a short real `max_sync_wait` and a held call: the call cannot
  finish before the scenario lets it, so they are deterministic as they are, and converting them would be a
  different scenario and not a more deterministic one.
