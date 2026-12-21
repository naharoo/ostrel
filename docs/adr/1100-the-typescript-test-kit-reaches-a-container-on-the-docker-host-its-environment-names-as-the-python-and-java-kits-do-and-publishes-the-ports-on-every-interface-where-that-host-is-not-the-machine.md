# 1100. The TypeScript test kit reaches a container on the Docker host its environment names, as the Python and Java kits do, and publishes the ports on every interface where that host is not the machine

- Status: Accepted. Amends [1018](1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md)
- Date: 2026-12-21

## Context

The TypeScript kit started a container with `--publish 127.0.0.1::<port>` and reached it at `127.0.0.1`. That is right where the Docker daemon is on the machine of the test and wrong everywhere else: with `DOCKER_HOST=tcp://...` (Docker-in-Docker in CI) the ports are published on the daemon's loopback, which the test cannot reach. The Python and Java kits stand on testcontainers, which reaches the container on the host named by `TESTCONTAINERS_HOST_OVERRIDE`, else by the host of `DOCKER_HOST`, and publishes on every interface. A review found the milestone document calling the failures of the TypeScript kit in a container "an environment and not a defect"; the hard-coded address is a defect of shipped SDK code.

## Decision

`containerHost` in `sdks/ts/packages/testkit/src/launch.ts` reads, from the environment the kit is given (the one that names `OSTREL_IMAGE`), `TESTCONTAINERS_HOST_OVERRIDE`, then the host of a `tcp://` or `ssh://` `DOCKER_HOST`; a `unix://` or `npipe://` address, or none, is loopback. Where the host is not loopback the ports are published on `0.0.0.0` (a port published on the daemon's loopback cannot be reached from elsewhere), and the endpoint and control URL name that host (an IPv6 address in brackets). A `DOCKER_HOST` that is not an address fails the start before docker is asked anything, naming the variable.

Not done: the kit does not detect that it runs inside a container and does not look for a gateway, as testcontainers does; inside a container the host is named by `TESTCONTAINERS_HOST_OVERRIDE`. The dev image of this repository carries no `docker` command line at all, so the container tests of the kit cannot run there whatever the host is (`spawn docker ENOENT`).

## Consequences

The three kits take the Docker host from the same two variables. The default, a local daemon, is unchanged: loopback on both the publish address and the endpoint. Tested by `launch.test.ts` (the resolution, every form of `DOCKER_HOST`) and `node.test.ts` (a node started with an override is reached there, and its container is run with the ports published on every interface; a malformed `DOCKER_HOST` starts nothing). Run against `ghcr.io/naharoo/ostrel:0.1.0` on the host, both the default and `TESTCONTAINERS_HOST_OVERRIDE=localhost` started a node and stopped it.

## Alternatives considered

- **A row in `DEFERRED.md`.** The fix is thirty lines with a test; a row would leave shipped code wrong for no gain.
- **Detecting a container and its gateway.** It adds a filesystem probe the tests of the kit cannot isolate from the machine they run on, and testcontainers' own rule for it is the one thing the override covers.
