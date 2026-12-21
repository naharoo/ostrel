# 1092. The Java kit takes a container as ready when the ready line is printed and its published ports accept a connection

- Status: Accepted
- Date: 2026-12-21

## Context

The Java kit's container path had no test, and the TypeScript kit had only tests with a fake node and a fake `docker`. The example suites are their first real runs. The TypeScript kit passed on its first real run and on 6 more. The Java kit passed once and then failed in 3 of 5 runs: the first call on a published port was refused (`ControlPortUnreachableError`, or a `ConnectException` from the SDK's own channel). The kit waited on the ready line alone ([ADR 1054](1054-a-test-kit-takes-a-node-as-ready-at-the-line-the-node-prints-and-not-at-an-answer-from-its-control-port.md)), and the Docker host opens a published port a few tens of milliseconds after the node has printed the line: over 25 containers the first accepted connection came 41 to 86 ms after the line.

## Decision

The line stays the readiness, and the kit does not poll an endpoint. A container is returned only when the published data port and the published control port each accept a TCP connection, tried until they do within the bound the line has, and a port that never does fails the start naming `host:port` with the container's output and removes the container. The test is on a `PortProbe` seam: a port that refuses three times is waited on, and a port that never accepts fails as above.

## Consequences

8 consecutive runs of `just example-tests-java` (96 tests) pass where 3 of 5 failed. The TypeScript kit has the same window in principle (it reads `docker port` after the line and returns), and was not seen to fail in 7 runs, the two `docker port` calls being slower than the window; it is not changed here and the risk is recorded rather than proved.
