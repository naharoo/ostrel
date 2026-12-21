# 0915. The Python test kit is the testkit extra of the ostrel package

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §4.1](../spec/04-repository-crates-build.md) described the Python project as "ostrel (runtime + testkit)": one PyPI package. The test kit starts a container with Testcontainers; a runtime that every application imports must not depend on Testcontainers and its transitive dependencies.

## Decision

`ostrel` on PyPI is the runtime; the test kit is its **`testkit` extra** (`pip install ostrel[testkit]`), a package `ostrel.testkit` in the same distribution whose imports of `testcontainers` are made only when it is imported. One name is published and one version is kept; the runtime's dependencies exclude `testcontainers`. §4.1 is amended in the change that records this.

## Consequences

An application depends on the runtime alone, and its tests ask for the extra.
