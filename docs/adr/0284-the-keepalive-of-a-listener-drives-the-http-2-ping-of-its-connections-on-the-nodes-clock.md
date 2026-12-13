# 0284. The keepalive of a listener drives the HTTP/2 PING of its connections, on the node's clock

- Status: Accepted
- Date: 2026-12-13

## Context

`keepalive: { interval, timeout }` of a listener was parsed and applied nowhere. [§6.6](../spec/06-deployment-runtime.md) says gRPC listeners send an HTTP/2 PING every `interval` and close a connection that does not answer within `timeout`, apart from the application-level `Keepalive` frame of the Session and of `Invoke`/`Attach`, which stays as it is. A node's waits run on the injected `Clock` ([§22](../spec/22-clustering-reapers.md)), so a test moves a keepalive by moving the clock.

## Decision

- The HTTP/2 server of a data listener is configured with `keep_alive_interval` and `keep_alive_timeout` from the listener's `keepalive`, and with a hyper `Timer` that reads and waits on the node's `Clock` (its monotonic reading, its `sleep_until`), never the runtime's timer.
- The PING is sent on an idle connection as well as on one with streams open (hyper's server default), and a peer that has not answered `timeout` after a PING is cut.
- The control port and the ops port send no PING: their connections stay as they were.
- The PING is separate from the Session's heartbeat and from the stream keepalive: neither counts as the other.

## Consequences

A node under a manual clock sends a PING when the clock reaches an interval, and cuts a silent peer when it reaches the timeout, which is how the unit tests show it. The two clocks are not mixed: no wait of the keepalive reads the host's timer.
