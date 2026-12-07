# 0169. A node binds every port before its control and data ports serve

- Status: Accepted
- Date: 2026-12-07

## Context

The control port and each data listener started to serve as soon as they were bound, one after the other. A later bind that failed aborted the start after an earlier listener had begun to accept connections, and a Responder that registered on it left registrations that outlive the abort. A node that answers on some of its ports is worse than one that is not there.

## Decision

- The ops port is bound and served first, because it only answers the probes, which say the node is not ready. The control port and every data listener are then bound, and none of them serves until the last bind succeeded. Serving then starts for the control port, then each data listener, in the order of the config.
- Each port logs `this node serves a port` with its `address`, from the node's own task, when it starts to be served. The line after the last `this node bound a port` is what lets a test see the order.

## Consequences

A start that aborts on a bind has served on no control or data port, which `serving` shows from the log. A node's ports are served within one scheduling round of each other instead of interleaved with the binds, which no client can tell.
