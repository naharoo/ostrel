# 0904. The publication of each SDK is proven by dry runs and a local registry on every pull request, and the real registries by the first tag

- Status: Accepted. Amended 2026-12-20: the decision claimed three proofs that were never built. Amended by [1063](1063-the-crates-are-installed-from-a-local-registry-directory-that-replaces-the-registry-the-consumer-names-and-the-resolution-is-read-back.md)
- Date: 2026-12-19

## Context

M9's last acceptance clause asks that all four packages install from their registries at one version and run the first acceptance criterion of M1. No registry holds a package of Ostrel, no agent may publish ([ADR 0823](0823-the-publishing-steps-of-the-release-workflow-are-first-run-by-the-first-tag-and-that-is-by-design.md) holds for four registries as it did for one), and a pipeline that can only be tested by publishing is not acceptable.

## Decision

Every pull request builds each package as it would be published and proves everything short of the registry: the crates are packaged and verified (`cargo package`, which compiles the packaged source), the Maven artefacts (the jar, the sources and javadoc jars, the POM with licence, source-control and developer metadata, and the signatures made with a key generated in the job for the purpose) are written to a local file repository and validated, `npm pack` and `npm publish --dry-run` run for both npm packages, and `python -m build` and `twine check` run for the Python distributions. A clean consumer of each language then installs the artefact and loads it: the two npm tarballs into an empty project that imports both, the wheel into a fresh virtual environment that imports `ostrel` and `ostrel.testkit`, the Maven artefacts into a Gradle project that resolves the test kit and the SDK it depends on from the staged files.

The steps that publish, and a post-publish job that installs `==<version>` from the real registries and loads each package the same way, run on a tag only, after the image. The first tag is their first run, as for the image, and [`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md) lists what the maintainer does before it.

## What this does not prove, and what was claimed and never built

The first version of this decision claimed three proofs that no code in the repository performs. They are struck rather than left standing, because a decision record asserting a check nobody wrote is worse than one that admits the gap: a reader takes the assertion for coverage and stops looking.

- **A local crates registry.** Nothing installs a `.crate` into a clean consumer. `cargo package` builds and compiles the packaged source, and the post-publish job adds the three crates from crates.io once they are real; between those two there is nothing. A local registry (`cargo` sparse index over a directory, or `cargo-local-registry`) would close it.
- **The consumer runs the first criterion of M1 through three nodes on Redis.** No consumer of any language does. All four resolve, install and import; none calls anything. The criterion is exercised by the end-to-end suites, from the repository and not from an installed package.
- **The post-publish job runs the consumer against the published image.** It does not: [`scripts/release/check-published.sh`](../../scripts/release/check-published.sh) installs each package from its registry and loads it, and starts no image.

The second and third are the same missing piece — a consumer built from the published packages that actually makes a call against a node — and it is real work, not a loose end. It is written up as a sized deferral rather than asserted here, and [`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md)'s acceptance table says what clause 6 is proven by and what it is not.

## Consequences

A release that would fail for a reason the dry run can see fails on a pull request. What it cannot see (a registry's refusal of a name, a missing namespace or credential) fails on the first tag, with the artefacts already proven, and [ADR 0914](0914-a-release-publishes-to-four-registries-in-a-fixed-order-and-a-version-already-published-is-skipped-where-the-registry-can-say-so-and-fails-loudly-where-it-cannot.md) says what a failed first tag costs.
