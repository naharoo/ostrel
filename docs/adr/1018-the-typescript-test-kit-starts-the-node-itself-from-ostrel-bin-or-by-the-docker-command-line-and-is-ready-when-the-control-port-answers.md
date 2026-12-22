# 1018. The TypeScript test kit starts the node itself, from `OSTREL_BIN` or by the docker command line, and is ready when the control port answers

- Status: Accepted. Amended by [1100](1100-the-typescript-test-kit-reaches-a-container-on-the-docker-host-its-environment-names-as-the-python-and-java-kits-do-and-publishes-the-ports-on-every-interface-where-that-host-is-not-the-machine.md): the kit reaches a container on the Docker host its environment names. Amended by [1093](1093-the-typescript-test-kit-reads-the-ready-line-from-the-childs-output-or-the-containers-log-and-no-longer-probes-the-control-port.md): the kit is ready at the line the node prints and its probe is gone. Amended by [1054](1054-a-test-kit-takes-a-node-as-ready-at-the-line-the-node-prints-and-not-at-an-answer-from-its-control-port.md): a kit takes a node as ready at the line it prints, so the probe of the control port stands only until the deferred row replaces it
- Date: 2026-12-19

## Context

[Spec §30.10](../spec/30-sdks-codegen.md) has the Java, TypeScript and Python kits start the `ostrel` container with Testcontainers, or a local binary where `OSTREL_BIN` is set, and [ADR 0903](0903-a-test-kit-takes-its-node-from-ostrel-image-or-ostrel-bin-and-the-released-image-is-tested-after-the-tag.md) fixes where the node comes from. The kit has to be proven where there is no registry and no daemon of a kind a library knows: in the SDK's own CI and in the development container, which reach docker through its command line and socket. A dev node has no readiness signal on a port a container publishes: it refuses every bind that is not loopback except the two a kit names ([ADR 0901](0901-ostrel-dev-takes-a-data-bind-and-says-so-loudly-where-it-is-not-loopback.md)), so its ops port, which answers `/readyz`, cannot be reached from outside a container.

## Decision

`OstrelNode.start` takes its node from the first of `OSTREL_BIN`, `OSTREL_IMAGE` and the released image of the SDK's own version, and never falls back: a variable that is set and empty is refused by name, and a failure to start says which of the three it tried and why. A binary is run as `ostrel --config <file> dev` with a config of its own that binds the one data listener, the control port and the ops port to free loopback ports. An image is run with `docker run --detach --rm --name <name> --publish 127.0.0.1::7700 --publish 127.0.0.1::7790 <image> dev --data-bind 0.0.0.0:7700 --control-bind 0.0.0.0:7790`, its host ports read with `docker port`, and it is removed with `docker rm --force`, by the `docker` on the path or the one an option names.

The node is ready when `GET /api/v1/contracts` on the control port answers 200, which holds for a binary and a container alike. A process that exits first fails the start with its exit code and what it printed on standard error. A node that does not answer within the time given (30 s unless an option sets it) is stopped and fails the start. The kit pushes a contract as `POST /api/v1/contracts:push` with `{package, descriptor_set (base64), force: false}`, and `client()` connects as the client `dev`, or the one named, with the secret `dev`, which a dev node does not check.

The kit uses `docker` and not Testcontainers: the kit depends on the runtime alone, the commands it needs are five, and a library would add a dependency tree to every test of every user for them. What a library would give is the reaper that removes a container of a test process that was killed; the kit removes the container on `stop()`, and `--rm` removes it when the node ends.

## Consequences

A killed test process leaves a container until someone stops it; a user who wants the reaper can start the node with Testcontainers and give the kit the endpoint through `OSTREL_ENDPOINT`. The kit's tests run the real child processes of a fake `ostrel` and a fake `docker` that record what they were asked; the example tests against the image of the commit run in CI. What would change this: a published image whose dev node answers `/readyz` on a published port, or a decision to take the dependency.

## Alternatives considered

- **Testcontainers for Node.** The spec's wording; rejected above for the dependency tree and because it cannot be proven here without a registry.
- **Reading the banner or the logs for the bound ports.** They are a format nobody promises; a published port and a probe are.
