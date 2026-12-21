# 0906. The runtime floors are Java 21, Node 22 and Python 3.11, and the continuous integration tests each floor

- Status: Accepted. Amends [0014](0014-sdk-design.md)
- Date: 2026-12-19

## Context

[ADR 0014](0014-sdk-design.md) (L117) and [§30.5](../spec/30-sdks-codegen.md) set the floors at Java 21, Node 20 and Python 3.10. By the upstream schedules Node 20 reached its end of life in April 2026 and Python 3.10 in October 2026, both before this decision; the toolchain image of the project carries Python 3.11. A floor nobody tests is a declaration nobody can rely on, and a developer on a newer interpreter reaches for `asyncio.TaskGroup`, `asyncio.timeout` and `ExceptionGroup`, which Python 3.10 lacks.

## Decision

The floors are **Java 21** (the long-term-support release; virtual threads are final in it), **Node 22** and **Python 3.11**. §30.5, §30.9 and M9's scope in §31 say so. The continuous integration tests each floor itself (a job on JDK 21, on Node 22 and on Python 3.11); a newer version is added to a job's matrix once the port is shown to support it, so that no floor is declared untested. The development tooling of the TypeScript gate (eslint 10 and its packages) accepts only Node `^20.19.0 || ^22.13.0 || >=24`, so the floor job pins `22.13`, the lowest Node 22 the tooling runs on, and the toolchain image carries a later 22 that satisfies it; the packages themselves declare `>=22`, the runtime floor, and the private tooling root declares `>=22.13`. This is a product decision the maintainer did not take and the orchestrator took on their behalf; it is flagged in the pull request.

## Consequences

An SDK may use what the floor has. A user on Node 20 or Python 3.10 is outside the supported range, which both ecosystems already consider ended.
