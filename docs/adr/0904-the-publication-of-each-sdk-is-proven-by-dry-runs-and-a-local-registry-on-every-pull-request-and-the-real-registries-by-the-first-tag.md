# 0904. The publication of each SDK is proven by dry runs and a local registry on every pull request, and the real registries by the first tag

- Status: Accepted
- Date: 2026-12-19

## Context

M9's last acceptance clause asks that all four packages install from their registries at one version and run the first acceptance criterion of M1. No registry holds a package of Ostrel, no agent may publish ([ADR 0823](0823-the-publishing-steps-of-the-release-workflow-are-first-run-by-the-first-tag-and-that-is-by-design.md) holds for four registries as it did for one), and a pipeline that can only be tested by publishing is not acceptable.

## Decision

Every pull request builds each package as it would be published and proves everything short of the registry: the crates are packaged and verified (`cargo package`, which compiles the packaged source), the Maven artefacts (the jar, the sources and javadoc jars, the POM with licence, source-control and developer metadata, and the signatures made with a key generated in the job for the purpose) are written to a local file repository and validated, `npm pack` and `npm publish --dry-run` run for both npm packages, and `python -m build` and `twine check` run for the Python distributions. A clean consumer of each language then installs the artefact from the local registry (a file repository, a tarball, a wheel, a local crates registry) and runs the first criterion of M1 through three nodes on Redis.

The steps that publish, and a post-publish job that installs `==<version>` from the real registries and runs the same consumer against the published image, run on a tag only, after the image. The first tag is their first run, as for the image; the clause is proven in full by it, and [`docs/milestones/M9.md`](../milestones/M9.md) lists what the maintainer does before it.

## Consequences

A release that would fail for a reason the dry run can see fails on a pull request. What it cannot see (a registry's refusal of a name, a missing namespace or credential) fails on the first tag, with the artefacts already proven, and [ADR 0914](0914-a-release-publishes-to-four-registries-in-a-fixed-order-and-a-version-already-published-is-skipped-where-the-registry-can-say-so-and-fails-loudly-where-it-cannot.md) says what a failed first tag costs.
