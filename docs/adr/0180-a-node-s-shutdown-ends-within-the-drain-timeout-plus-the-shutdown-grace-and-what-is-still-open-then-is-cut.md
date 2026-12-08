# 0180. A node's shutdown ends within `node.drain_timeout` plus `node.shutdown_grace`, and what is still open then is cut

- Status: Accepted
- Date: 2026-12-08

## Context

The drain of a node already waits for the data Listeners' and the control port's connections for at most
`node.drain_timeout`. Two things are not bounded. The tasks a connection runs on are not stopped when that wait
is abandoned, so a node embedded in a program whose runtime outlives the node keeps the sockets of a client
that never closes, and the node says nothing about it. The ops port is stopped after the drain and waited for without
limit, so one request on it that never ends keeps the node from exiting, and a rolling restart waits for it.

The spec asks that `terminationGracePeriodSeconds` be at least `node.drain_timeout` plus 5 s.

## Decision

- A new key `node.shutdown_grace` (duration, default 5 s, must be greater than zero: a zero is the violation
  `NotPositive` at `node.shutdown_grace`). It starts **after** the drain's own `node.drain_timeout`, never in
  its place, so it cannot cut a drain the spec allows; the whole shutdown ends within `node.drain_timeout` plus
  `node.shutdown_grace`, which is what the 5 s of margin in the pod's termination grace is for.
- It bounds the stop of the ops port, which is the last thing a node stops: the ops port stays up through the
  drain so probes see `/readyz` answer 503.
- At each bound (`node.drain_timeout` for the data Listeners and the control port, `node.shutdown_grace` for
  the ops port) every connection still open on those ports is cut: its reads end and its writes fail, so the
  connection and its socket close. A node that cuts at least one connection logs one `warn!` naming how many
  it cut and on which ports. A node whose connections all ended before the bound logs nothing.
- A shutdown that had to cut connections is still a clean stop: the exit code is 0.
- A call in flight on a cut connection: its caller's stream breaks. The call lives in the Backend, so it is
  neither cancelled nor executed again by the cut; a request-response caller re-attaches through any node and
  the responder's attempt goes on and is delivered.
- The testkit's `Node::shutdown` runs the same code, so it ends within the same bounds.

## Consequences

A stuck client can no longer hold a rolling restart. A scrape or probe on the ops port that is mid-request when
the grace runs out is cut. Both bounds are set by the operator.

## Alternatives considered

- Reusing `node.drain_timeout` for the ops port: the ops port stays up through the drain, so its stop would
  have no time left, and a shutdown that gives it none would cut every scrape in flight at the end of every
  drain.
- A fixed constant for the ops port: an unconfigurable timescale in a place the operator has to fit into the
  pod's grace.
