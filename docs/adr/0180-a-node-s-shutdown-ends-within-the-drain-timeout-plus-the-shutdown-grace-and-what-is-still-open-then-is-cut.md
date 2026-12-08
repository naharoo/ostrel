# 0180. A node's shutdown ends within `node.drain_timeout` plus `node.shutdown_grace`, and what is still open then is cut

- Status: Accepted
- Date: 2026-12-08

## Context

The drain of a node already waits for the data Listeners' and the control port's connections for at most
`node.drain_timeout`. Three things are not bounded. The tasks a connection runs on are not stopped when that wait
is abandoned, so a node embedded in a program whose runtime outlives the node keeps the sockets of a client
that never closes (a standalone process exit, or an embedding runtime's drop, closes them anyway, so only a node
on a runtime that outlives it shows the cut). The ops port is stopped after the drain and waited for without
limit. The housekeeping's stop and the lease give-up have no bound past the drain timeout either.

The spec asks that `terminationGracePeriodSeconds` be at least `node.drain_timeout` plus 5 s.

## Decision

- A new key `node.shutdown_grace` (duration, default 5 s, must be greater than zero: a zero is the violation
  `NotPositive` at `node.shutdown_grace`). It starts **after** `node.drain_timeout`, never in its place, so it
  cannot cut a drain the spec allows. The end of the shutdown is `node.drain_timeout` plus
  `node.shutdown_grace` from the start of the drain; the whole shutdown ends by then.
- At `node.drain_timeout`, every connection still open on the data Listeners and the control port is cut: its
  reads end and its writes fail (vectored writes too), so the serving task ends and the socket closes. The drain
  then waits, beside the housekeeping, until no tracked connection is open, and stops the housekeeping and gives
  the lease up, all under the end of the shutdown. The lease is given up only after those connections have
  closed, so a handler the cut interrupted still has its reapers and the node its lease. A connection still open
  at the end of the shutdown is said once with its count and the lease is given up anyway. hyper ends a
  handler when its connection is dropped, but this is not relied on beyond that wait: the wait is a condition
  on the connection being dropped, bounded by the end of the shutdown.
- A leave the Backend does not answer by the end of the shutdown is abandoned with a warning; the lease expires
  by itself, so no delivery guarantee is weakened. The spec's termination-grace sentence is unchanged; a new
  sentence says that with `node.shutdown_grace` above 5 s the termination grace must cover both.
- The ops port stays up through the drain so probes see `/readyz` answer 503. It is stopped after the drain,
  waited for at most `node.shutdown_grace` and never past the end of the shutdown, and its open connections are
  cut then.
- What holds a connection open at a bound is a client that does not acknowledge the shutdown ping (the graceful
  shutdown's second GOAWAY waits for it).
- A node that cuts at least one connection logs a `warn!` per bound that ran out, naming the bound (drain
  timeout or shutdown grace) and how many connections it cut: up to two warnings per shutdown. A bound that cut
  nothing logs nothing.
- A shutdown that had to cut connections is still a clean stop: the exit code is 0.
- A request-response call in flight on a cut connection: its caller's stream breaks. The call lives in the
  Backend, so it is neither cancelled nor executed again by the cut; the caller re-attaches through any node and
  the responder's attempt goes on and is delivered. A streaming call on a cut connection is subject to the
  streaming spec's rule for a caller stream closed without Cancel and ends as that says.
- The testkit's `Node::shutdown` runs the same code, so it ends within the same bounds; its sockets close
  when its runtime is dropped whether or not the cut happened, which is why the proof of the cut lives in the
  `ostrel` crate, on the test's own runtime.

## Consequences

A stuck client can no longer hold a rolling restart. A scrape or probe on the ops port that is mid-request when
the grace runs out is cut. Both bounds are set by the operator.

## Alternatives considered

- Reusing `node.drain_timeout` for the ops port: the ops port stays up through the drain, so its stop would
  have no time left, and a shutdown that gives it none would cut every scrape in flight at the end of every
  drain.
- A fixed constant for the ops port: an unconfigurable timescale in a place the operator has to fit into the
  pod's grace.
