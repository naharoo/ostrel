# 0168. A node logs each address it bound, and the tests bind port zero and read them

- Status: Accepted
- Date: 2026-12-07

## Context

The binary tests, the in-process node tests and the end-to-end harness bound a port, released it and handed its number to a node; another process (nextest runs many test processes at once) could take it in between, and the node then exited on the bind. The harness answered by starting the node again on other ports, which with [ADR 0167](0167-a-node-that-does-not-run-gives-back-the-lease-it-took.md) missing left a ghost node behind. The node had no way to say which ports it bound, except to an embedding.

## Decision

- A node logs one line at `info` for each address it binds, as it binds it: `this node bound a port` with `port` (`ops`, `control` or `listener`), `listener` (the Listener's name, for a listener) and `address`. A node configured on port zero says which port it got, which an operator can use as well.
- The tests and the harness configure `127.0.0.1:0` and read the ports from those lines, waiting for the line that says the node is ready, which is a condition. No test binds a port and releases it for a node. A test that needs a port a node cannot have holds a listener on it for the whole test (`startup_abort`, the embedded bind failure). The harness starts a node once and says why it did not start; `Ports::allocate` and the repeated start are gone.
- No address of one node is needed by another before it starts: the nodes of a cluster share Redis, not each other's addresses, and nothing advertises an address.

## Consequences

Port reuse between a stopped and a started node is no longer possible to collide on, and the e2e harness's `/readyz` probe cannot meet another process that listens on the port. A test that asserted that no port of a refused node accepts asserts that the node logged no bound port.
