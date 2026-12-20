# 1053. The Java test kit starts a node through Testcontainers or a binary on port zero, and pushes contracts as JSON to the control port

- Status: Accepted
- Date: 2026-12-20

## Context

[Spec §30.10](../spec/30-sdks-codegen.md) requires a container-based test kit for Java: it starts `ostrel dev`, publishes the data and control ports, pushes contracts from the generated descriptor sets through the control port and hands a test a configured client. [ADR 0903](0903-a-test-kit-takes-its-node-from-ostrel-image-or-ostrel-bin-and-the-released-image-is-tested-after-the-tag.md) fixes where the node comes from, and [ADR 0905](0905-the-packages-of-the-sdks-are-io-github-naharoo-ostrel-sdk-naharoo-ostrel-sdk-ostrel-and-the-crate-ostrel-sdk-and-the-java-packages-are-io-github-naharoo-ostrel.md) names the published artefact. The Python kit settled the same ground in [ADR 0988](0988-the-python-test-kit-starts-a-node-behind-one-small-interface-a-binary-on-port-zero-or-an-image-on-the-two-fixed-ports-and-pushes-contracts-as-json-to-the-control-port.md) and the TypeScript kit in [ADR 1018](1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md); this decision settles it for Java, which is the third and last.

The facts it rests on are the dev node's: it logs one JSON line per bound port (`this node bound a port`, with `port`, `listener` and `address`) and one line when it is ready (`this node is ready`); it refuses a non-loopback bind unless `--data-bind` and `--control-bind` name it ([ADR 0901](0901-ostrel-dev-takes-a-data-bind-and-says-so-loudly-where-it-is-not-loopback.md)); its gRPC Listener serves the token endpoint and hands a token to any client id without checking a secret; and its control port takes `POST /api/v1/contracts:push` with no token.

## Decision

- **One interface, two starters**, as the Python kit has: a `NodeStarter` takes a `NodeSource` and answers with a running node — its host, data port, control port and a stop. `OstrelNode.start` resolves the source as `OSTREL_BIN`, else `OSTREL_IMAGE`, else `ghcr.io/naharoo/ostrel:<the SDK's version>`, **never falling back** from one to the next, and refuses either variable set to nothing, by name. A start that fails says which source it tried, what chose it, and what the node printed.
- **A binary runs on ports it picks itself.** `ostrel dev --config <file> --data-bind 127.0.0.1:0 --control-bind 127.0.0.1:0 --log-format json`, with a config the kit writes that binds the data Listener `dev`, the control port and the ops port to loopback port zero, so any number of nodes run side by side. The kit reads the ports from the `this node bound a port` lines of the data Listener and the control port, and takes neither until both have been said.
- **An image runs through Testcontainers** on the two ports the container names: `dev --data-bind 0.0.0.0:7700 --control-bind 0.0.0.0:7790`, both exposed, the host and the mapped ports Docker's answer, and the container's logs reported when a start fails. Testcontainers rather than the `docker` command line the TypeScript kit drives ([ADR 1018](1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md)): on the JVM it is the library every test suite of this kind already carries, it resolves a Docker environment the test's own machine chooses, and its wait strategy reports a container that exits before it is ready — which a command-line path has to write for itself.
- **Readiness is the node's own line**, `this node is ready`, and never earlier, for a binary and a container alike. The rule is one for all three kits and is recorded on its own, in [ADR 1054](1054-a-test-kit-takes-a-node-as-ready-at-the-line-the-node-prints-and-not-at-an-answer-from-its-control-port.md).
- **Contracts are pushed as JSON.** `POST /api/v1/contracts:push` with `{package, descriptor_set (base64), force: false}`, over the JDK's own HTTP client, with no credentials; a refusal carries the status and the body it was refused with.
- **The client** is a `Config` for the data port, the token endpoint that port serves and a client-secret credential for an id the test may choose — `dev` with the secret `dev` by default, neither of which a dev node checks. The same `Config` configures a Responder.
- **Thin adapters, no coverage exclusion.** What touches the operating system and Docker is behind two seams the kit's own tests fill with stand-ins that record every call — a process spawner and a container — so no test of the kit needs a daemon. The real Testcontainers path is therefore **not exercised by any test in the repository**: the Java example tests that would exercise it are the work M10 owes.

## Consequences

Java reaches the same test kit the other two ports have, with the same precedence, the same contract push and the same client, so a reader of one kit can read the others. The kit's own suite needs no Docker, which keeps it in `just ready-java`. The container mechanism now differs by language — Testcontainers in Java and Python, the `docker` command line in TypeScript — which [§30.10](../spec/30-sdks-codegen.md) states rather than leaving to a reader who finds one kit and assumes the rest.

`org.testcontainers:testcontainers` is a new dependency of the published `io.github.naharoo:ostrel-testkit` and therefore of every user of the kit, at `implementation` scope and nowhere else.

The real container path having no test in this repository is the risk this decision carries. It is stated here and owned by the example tests M10 owes, rather than left to be discovered by the first user.

## Alternatives considered

- **The `docker` command line, as TypeScript drives it.** Rejected for Java: the dependency a container library adds is one a JVM test suite already carries, and the behaviour the command line would have to reimplement — resolving the Docker environment, mapping published ports, failing on a container that exits before it is ready — is what the library is.
- **Reading `/readyz` of the ops port.** Rejected as it was for Python and TypeScript: a dev node binds the ops port on loopback inside its container and refuses to publish it.
- **A fixed port for a binary.** Rejected: two test processes on one machine collide, which the determinism rules forbid.
