# 0094. The end-to-end harness: node processes on Redis, in one test binary

- Status: Accepted. Amended by [0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md)
- Date: 2026-12-05

## Context

The acceptance criteria of [§31](../spec/31-milestones.md) for the first milestone name behaviour that only a cluster shows: a call crossing three nodes through the Backend, a node killed under a call, a responder process killed under its attempt, a contract push the cluster rejects. [`ostrel-testkit`](0089-testkit-an-embedded-node-a-test-starts-and-drops.md) runs one embedded node on the in-memory Backend with no authentication, so it cannot show any of them. Each test binary that links the node costs gigabytes of target directory, and a hosted runner's disk already ran out once.

## Decision

**Nodes are processes.** `ostrel-e2e` starts `ostrel serve` as child processes on a Redis container that `testcontainers` starts, after running `ostrel migrate`, each with its own config file, loopback ports and shrunk intervals (a heartbeat of a third of a lease, a lease of four seconds, a reaper interval of a second). A node is ready when `/readyz` answers 200. `kill` is `SIGKILL`, `terminate` is `SIGTERM`. Nothing of a node is embedded, so a scenario sees what an operator sees: exit codes, logs, probes and what survives a process.

**The binary under test is a bin target of `ostrel-e2e`.** `ostrel-e2e-node` calls the entry point of the `ostrel` binary, so cargo builds it beside the tests, the tests find it through `CARGO_BIN_EXE_ostrel-e2e-node`, and no recipe has a build step of its own. `ostrel-e2e-responder` is a second bin target: a responder of the orders and billing contracts that runs as a process, so a scenario can kill it and a scenario can script what its handlers do through the `order_id` of the call it makes.

**One test binary.** Every scenario is a module of `tests/e2e/main.rs`, one file per group, so the node is linked once for the tests and a later group adds a module without a new binary.

**Ports.** `serve` cannot report the ports it bound, so a node's three ports are taken by holding three loopback listeners at once, and released together just before the node starts. A node that exits while it starts is started again on other ports, three times, so a port another process took in between does not fail a test.

**Isolation.** Each test starts its own Redis container, its own issuer of control tokens, its own nodes and its own directory of config files, all removed or killed when the test's cluster is dropped.

**Control tokens.** The control port of a node accepts tokens of the issuers its config names. Each cluster runs a small issuer of its own: a JWKS endpoint and an ES256 signer, so a scenario pushes a contract as a real admin and as a caller with no token or the wrong role.

**A load balancer the test controls.** An SDK client names one endpoint. `Proxy` is a TCP relay in front of nodes: it can point at other nodes, cut every connection, or swallow what crosses it, which is how a scenario kills the node a caller is on and lets the caller attach through another.

**Waits are conditions.** Every wait is `until(what, within, probe)` or `bounded(what, within, future)` and names what it waits for; a tolerance is a spec quantity plus the named `GRACE`. A responder says what its handlers do on standard output, and a scenario awaits those lines.

**Clock of the second criterion.** The criterion's long call is a call whose deadline is two minutes, held at a gate in the responder while the node it was admitted on is killed. The scenario runs in real time with shrunk intervals and never waits out the two minutes. The `test-clock` feature of the Redis adapter is a build feature that no node binary honours, and wiring it through an entry point would change what the binary under test is.

**The third criterion.** A responder reaches the cluster through a `Proxy`; its node is killed and the proxy is pointed at another node, so the responder's session resumes there.

**The sixth criterion.** The Backend conformance suite runs on both Backends in `just conformance` and in `just test`, which `just ready` and `just ci` run before `just e2e`. This suite does not repeat it.

**Concurrency.** The `e2e` recipe runs two tests at a time, since each starts a Redis and three nodes.

## Consequences

A scenario runs against the same binary an operator runs, and a defect that only a second process or a killed one shows is found here. The suite is slower than an embedded one: a cluster takes about five seconds to come up.

The contracts a scenario can serve are the ones a node of this release admits. An op that sets an idempotency key is refused at registration (`idempotency is not supported yet`), so of the testkit's example contracts only the ops without a key are served: `acme.orders.v1.Orders/Move` and `Cancel`, and `acme.billing.v1.Invoices/Issue`.

Nothing waits for a responder to register ([DEFERRED.md](../DEFERRED.md)), so a scenario calls the cheapest op until one is answered.
