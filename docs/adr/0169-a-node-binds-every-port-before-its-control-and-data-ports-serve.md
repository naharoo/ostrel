# 0169. A node binds every port before its control and data ports serve

- Status: Accepted
- Date: 2026-12-07

## Context

The control port and each data listener started to serve as soon as they were bound, one after the other. A later bind that failed aborted the start after an earlier listener had begun to accept connections, and a Responder that registered on it left registrations that outlive the abort. A node that answers on some of its ports is worse than one that is not there.

## Decision

- The ops port is bound, listening and served first, because it only answers the probes, which say the node is not ready. The control port and every data listener are then *bound without listening*: a client that connects to one of them is refused, as it is to an address nobody holds. Only when the last bind succeeded does each of them start to listen, and then to serve, for the control port first, then each data listener in the order of the config. Port zero reads its port back from the bound socket.
- Each of them logs `this node listens on a port` and then `this node serves a port` with its `address`, from the node's own task. The listens come after the last `this node bound a port`, which is what lets a test see the order.
- No stop check follows the first of these ports starting to serve: from then on a shutdown is a drain. The last check is immediately before the ports start to listen.

## Consequences

A start that aborts on a bind has served on no control or data port, which `serving` shows from the log. A node's ports are served within one scheduling round of each other instead of interleaved with the binds, which no client can tell: a connect before every port is bound is refused, and none is accepted into a backlog that a later failed bind would reset.

A `listen` that fails after an earlier port began to listen aborts the start the same way, and the ports already listening are closed with it: a connection a client had made to one of them, still in its backlog, is reset, and no request was read from it, so nothing was served on it.
