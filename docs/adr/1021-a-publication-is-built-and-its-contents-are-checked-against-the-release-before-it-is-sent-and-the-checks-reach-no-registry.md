# 1021. A publication is built and its contents checked against the release before anything is sent, and the checks reach no registry

- Status: Accepted. Amends [0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md)
- Date: 2026-12-19

## Context

[ADR 0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md) made the tag publish the image and the binaries; [ADR 0907](0907-publishing-secrets-live-in-a-protected-release-environment-and-oidc-replaces-a-secret-wherever-a-registry-allows-it.md) put secrets in the `release` environment, and [ADR 0919](0919-the-release-workflow-can-be-run-by-hand-as-a-dry-run.md) added the run by hand. A dry run that only exits zero does not show that the package holds the right files.

## Decision

Every pull request, push to master and run by hand builds each package as its registry would hold it (`cargo package`, `npm pack`, Gradle to a file repository, `python -m build` with `twine check --strict`, the image as an OCI archive) and `scripts/release/artefacts.py` checks name, version equal to the workspace version, licence metadata, the files a package carries and those it must not, and for Maven sources and javadoc jars, signatures, checksums and POM fields. Each artefact is then installed into a clean consumer. Maven artefacts are signed with a key made for the run; the real key never enters a dry run. A run by hand also asks each registry, read-only, whether the version is free, the same, or different (`plan`). The tag publishes in the order image, crates.io, Maven Central, npm, PyPI, each job needing the one before, from the artefacts built in the same run. A workflow test fails if a job outside a tag push holds an environment, a secret or a write, and the publish scripts refuse any run that is not the push of `v<workspace version>`.

## Consequences

The dry run cannot prove a registry's acceptance: names, namespaces, credentials and policy are first tried by the tag. A failed release costs a version number.
