# 1092. A container kit takes a container as ready at the ready line and then when each of its published ports answers a request

- Status: Accepted. Amends [1054](1054-a-test-kit-takes-a-node-as-ready-at-the-line-the-node-prints-and-not-at-an-answer-from-its-control-port.md): the line stays the readiness, and a kit that runs a container also waits for the ports it reaches the container by
- Date: 2026-12-21

## Context

The Java kit's container path had no test, and the TypeScript kit had only tests with a fake node and a fake `docker`. The example suites are their first real runs. The Java kit passed once and then failed in 3 of 5 runs: the first call on a published port was refused (`ControlPortUnreachableError`, or a `ConnectException` from the SDK's own channel). The kit waited on the ready line alone ([ADR 1054](1054-a-test-kit-takes-a-node-as-ready-at-the-line-the-node-prints-and-not-at-an-answer-from-its-control-port.md)), and the Docker host opens a published port a few tens of milliseconds after the node has printed the line: over 25 containers the first accepted connection came 41 to 86 ms after the line.

The window is a property of the Docker host and not of a language. The TypeScript and Python kits had it too, and were green only because of how long they took between the line and their first call: about 90 ms of `docker port` calls in TypeScript against a window measured up to 86 ms, and in Python the one-second poll of Testcontainers' log wait, which is elapsed time and not a condition.

A published port on Docker Desktop also **accepts a connection with nothing listening behind it**: the host's forwarder listens, and a connection to it is closed at the first read. So "the port accepts a connection" proves the forwarder and nothing about the node. Measured against the image on Docker Desktop 29.8.2, in 40 runs with a request put to both ports from the moment `docker run` started: the port refused for up to 29 ms after the line was read; every request put after the line was either refused or answered with a status line; none was accepted and left without an answer. A request put before the line was sometimes accepted and closed without a word, which is the forwarder alone.

## Decision

The line stays the readiness, and no kit polls an endpoint for readiness. **After the line, each of the three container kits waits until the published data port and the published control port each answer a request**: one HTTP request, `GET /`, answered by a status line of any status. The answer is a fact about reachability through the published port: it says nothing about whether the node is ready, which only the line says, and it is never asked before it. A connection that is merely accepted is not an answer, and neither is a connection closed without a word or an answer that is not HTTP.

- One bound, the one the line has, covers both ports. A failure names `host:port` and what the last attempt found, and the container's output, and removes the container.
- The wait is on a seam of two parts in each kit, a probe and a clock the tests move, so no test waits on real time. The tests hold the race open with a fake whose port gives no answer a fixed number of times after the line, and test the real probe against loopback listeners that answer, accept and close without a word, or say something that is not HTTP.
- The probe depends on running after the line: on its own it proves the forwarder as much as the node, and it is not a substitute for the line.

## Consequences

The Java kit's 3 of 5 failures, and the window in the other two kits, are closed by a condition, not by elapsed time. A node whose published port answers late fails the start after the bound with what it last found, instead of failing the first call of a test.

## Alternatives considered

- **Poll the control port until it answers 200, as the readiness.** Rejected by [ADR 1054](1054-a-test-kit-takes-a-node-as-ready-at-the-line-the-node-prints-and-not-at-an-answer-from-its-control-port.md): the control port answers before the node has loaded its contracts.
- **A TCP connect, as the Java kit first did.** Rejected for the reason above: the forwarder accepts with nothing behind it.
