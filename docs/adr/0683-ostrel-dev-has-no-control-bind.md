# 0683. ostrel dev has no --control-bind

- Status: Accepted. Amended by [0744](0744-ostrel-dev-takes-a-control-bind-and-says-so-loudly-where-it-is-not-loopback.md)
- Date: 2026-12-17

## Context

Decision 35 allowed an override of the loopback bind of a dev node's control port, and a dev node's UI has no login.

## Decision

The override is not built. A dev node refuses a control bind that is not loopback, which bounds who reaches its login-less UI. The row of `DEFERRED.md` names the maintainer as owner.

## Consequences

Nobody can share a dev node's UI across machines; a node with a real config does that.
