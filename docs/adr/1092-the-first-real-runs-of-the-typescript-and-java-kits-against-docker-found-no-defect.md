# 1092. The first real runs of the TypeScript and Java kits against Docker found no defect

- Status: Accepted
- Date: 2026-12-21

## Context

Every test of the TypeScript kit used a fake node and a fake `docker`, and the Java kit's container path had no test at all. M10g's suites are their first real runs.

## Decision

Recorded as a result: against the image of the commit, the TypeScript kit reads the ready line from `docker logs --follow`, finds its ports with `docker port` and calls the node, and the Java kit starts a container through Testcontainers, waits on the ready line and calls it; both pass all their tests and leave no container behind. Neither kit was changed.

## Consequences

Two things the runs showed that the kits do not do: the TypeScript kit needs a `docker` command line on the path and the dev container has none, so its recipe, like the Java one, runs where Docker is. A node the kit started inside a container whose Docker socket is a sibling's is not reachable on `127.0.0.1`; CI and the host are not that.
