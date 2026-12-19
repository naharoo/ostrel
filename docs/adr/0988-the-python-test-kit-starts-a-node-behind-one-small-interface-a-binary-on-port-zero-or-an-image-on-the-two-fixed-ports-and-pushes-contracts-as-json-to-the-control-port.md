# 0988. The Python test kit starts a node behind one small interface: a binary on port zero or an image on the two fixed ports, and pushes contracts as JSON to the control port

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0903](0903-a-test-kit-takes-its-node-from-ostrel-image-or-ostrel-bin-and-the-released-image-is-tested-after-the-tag.md) fixes where the Python kit takes its node from, and [ADR 0915](0915-the-python-test-kit-is-the-testkit-extra-of-the-ostrel-package.md) makes the kit the `testkit` extra. This decision settles how the kit starts a node, learns where it listens, pushes the contracts of a test and gives the test a client. The facts it rests on: a dev node logs one JSON line per bound port (`this node bound a port`, with `port` and, for a Listener, `listener`) and one line when it is `ready` (`this node is ready`); its ops port and its `http` Listener have fixed default binds, so two nodes of one machine collide unless the config moves them; its gRPC Listener serves the token endpoint and hands a token to any client id with no credentials; its control port takes `POST /api/v1/contracts:push` with no token.

## Decision

- **One interface, two starters.** A `NodeStarter` takes a `NodeSource` and returns a running node: the host, the data port and the control port, and a `stop`. `BinaryStarter` runs `OSTREL_BIN`; `ContainerStarter` runs `OSTREL_IMAGE` or the released image. `start_node` picks the starter by the source of ADR 0903 and, when it fails, raises `NodeUnavailableError` naming the source that was tried, the setting that chose it and why it failed, and saying that none of the others is tried.
- **A binary runs on port zero.** `ostrel dev --config <file> --data-bind 127.0.0.1:0 --control-bind 127.0.0.1:0`, where the config the kit writes into a directory of its own moves the `http` Listener and the ops port to port zero as well, so any number of nodes run side by side. The kit reads the ports from the `this node bound a port` lines and takes the node as ready at `this node is ready` and never earlier. A node that exits first fails the start with its status and the whole of its output; a node that says neither within a bound is killed and its output so far is reported.
- **An image runs on the two ports the image names.** `dev --data-bind 0.0.0.0:7700 --control-bind 0.0.0.0:7790` ([ADR 0901](0901-ostrel-dev-takes-a-data-bind-and-says-so-loudly-where-it-is-not-loopback.md)), both published by Testcontainers, ready by the same log line (`LogMessageWaitStrategy`, which also fails when the container exits first). The host and the mapped ports are Docker's answer.
- **Contracts are pushed as JSON.** `POST /api/v1/contracts:push` with `{package, descriptor_set (base64), force}`, over the standard library's HTTP client, with no credentials. The package is the one of the files that declare a service; a set with no service, or with services in two packages, is refused before anything is sent. A refusal of the port raises with its status and its body.
- **The client** is `Ostrel.connect` of a `Config` for the data port, the token endpoint the data port serves and a client-secret credential for an id the test may choose (`ostrel-testkit` by default); the node ignores the secret. The same `Config` is what a Responder of the SDK is configured with.
- **Thin adapters, no coverage exclusion.** The calls that touch the operating system and Docker are in two small modules that take the process spawner and the container class as parameters; their unit tests use stand-ins that record every call, and the real spawner is run against a real child process. The Testcontainers class itself is exercised by the example tests, and no file of the kit is excluded from the coverage gate.

## Consequences

A test of the kit never needs Docker. A kit that cannot start a node fails with one message that names the source, the setting and the reason. The `http` Listener of a container is not published, so the token endpoint of the data port is what a client uses in both modes.

The Testcontainers floor is 4.13, the first release with `LogMessageWaitStrategy`.

## Alternatives considered

- **A fixed port per node for a binary.** Two test processes on one machine collide, which the determinism rules forbid.
- **Reading `/readyz` of the ops port.** A dev node's ops port is loopback inside its container and cannot be published.
- **`wait_for_logs` of Testcontainers.** It polls on its own clock and returns neither the exit status nor the output on a node that exits; the wait strategy fails on an exit with both.
