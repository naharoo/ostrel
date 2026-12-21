# 1093. The TypeScript test kit reads the ready line from the child's output or the container's log, and no longer probes the control port

- Status: Accepted. Amends [1018](1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md): the kit is ready at the line the node prints, and its probe of the control port is gone
- Date: 2026-12-21

## Context

[ADR 1054](1054-a-test-kit-takes-a-node-as-ready-at-the-line-the-node-prints-and-not-at-an-answer-from-its-control-port.md) decided that a test kit takes a node as ready when it prints `this node is ready`, and never earlier, and left the TypeScript kit on its probe of `GET /api/v1/contracts` until a row replaced it. That kit drives `docker` itself rather than a container library, so it read no output. A node serves its control port and its data Listeners and only then waits for its contracts to load; the probe answered 200 inside that window, and a test that pushed a contract and called its op raced the node.

## Decision

**The TypeScript kit is ready when the node's output carries the line `{"msg":"this node is ready"}`, and at no earlier event.** The probe, its 25 ms pause and its endpoint are deleted.

- **A binary**: the kit reads the child's standard output through a pipe that exists from the spawn, so a line written before any listener was added is kept and read. Standard error is kept only to name what a node that exited first said.
- **An image**: after `docker run --detach`, the kit runs `docker logs --follow <name>`, which replays the container's log from its start, so a line said before the reader attached is not missed. Standard output and standard error are both read, each by its own line reader.
- **Lines** are the complete lines of the stream, whatever the chunks cut: a line arriving in two chunks is one line once its end arrives, and a partial line is never read.
- **Ports** are still learned as before (the bound-port lines for a binary, `docker port` for an image), and only after the line. A binary that says it is ready without having said its ports fails naming that.
- **Failures** are kept: a binary that exits first fails naming its status and what it printed; a container whose log ends first fails naming what it said; a node that never says the line within `readyWithinMs` fails saying what it was waiting for, and is stopped, its container removed.

The Java kit matches the line as the `msg` of a JSON log line, the Python kit as the text of the line; the TypeScript kit follows the Java reading, the `msg` field. The three kits take the node as ready at that line and at no other event. A kit that runs a container then also waits, after the line, for each published port to answer a request ([ADR 1092](1092-a-container-kit-takes-a-container-as-ready-at-the-ready-line-and-then-when-each-of-its-published-ports-answers-a-request.md)), which is about reaching the node and not about its readiness; the end-to-end harness waits on the line for a node it runs as a process, and on `/readyz` as well.

## Consequences

The TypeScript kit can no longer report ready before the node is. A change to the line breaks four readers loudly. The kit's public shape is unchanged; `readyWithinMs` is now the time the node has to say it is ready.

## Alternatives considered

- **Keep the probe and add the line.** Rejected: the probe adds nothing the line does not say, and keeping it leaves a second, weaker answer to the same question.
- **Read the container's log through the Docker engine API instead of `docker logs`.** Rejected: the kit's premise is the `docker` command line, and `docker logs --follow` replays from the start.
