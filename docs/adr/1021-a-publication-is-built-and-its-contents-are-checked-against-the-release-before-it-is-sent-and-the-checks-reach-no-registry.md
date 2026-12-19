# 1021. A publication is built and its contents checked against the release before anything is sent, and the checks reach no registry

- Status: Accepted. Amends [0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md)
- Date: 2026-12-19

## Context

[ADR 0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md) made the tag publish the image and the binaries; [ADR 0907](0907-publishing-secrets-live-in-a-protected-release-environment-and-oidc-replaces-a-secret-wherever-a-registry-allows-it.md) put secrets in the `release` environment, and [ADR 0919](0919-the-release-workflow-can-be-run-by-hand-as-a-dry-run.md) added the run by hand. A dry run that only exits zero does not show that the package holds the right files.

## Decision

Every pull request, push to master and run by hand builds each package as its registry would hold it (`cargo package`, `npm pack`, Gradle to a file repository, `python -m build` with `twine check --strict`, the image as an OCI archive) and `scripts/release/artefacts.py` checks name, version equal to the workspace version, licence metadata, the files a package carries and those it must not, and for Maven sources and javadoc jars, signatures, checksums and POM fields. Each artefact is then installed into a clean consumer. Maven artefacts are signed with a key made for the run; the real key never enters a dry run. A run by hand also asks each registry, read-only, whether the version is free, the same, or different (`plan`). The tag publishes in the order image, crates.io, Maven Central, npm, PyPI, each job needing the one before, from the artefacts built in the same run. A workflow test fails if a job outside a tag push holds an environment, a secret or a write, and the publish scripts refuse any run that is not the push of `v<workspace version>`.

## Consequences

The dry run cannot prove a registry's acceptance: names, namespaces, credentials and policy are first tried by the tag. A failed release costs a version number.

## Build tools fetched at release time

[ADR 0027](0027-licensing-and-dependency-policy.md) lists the licences a dependency of the product may have. The packaging scripts also fetch tools that are never linked into a crate, package or image and never shipped to a user: they run on the release runner and in the dry run, and none holds a secret. Their declared licences, read from the registries' metadata for the versions the scripts resolve (`build` 1.6.1, `twine` 7.0.0, `hatchling` 1.33.0) and from the Gradle 9.9.4 distribution:

| Tool | Licence |
|---|---|
| `build` | MIT |
| `twine` | Apache-2.0 |
| `hatchling` (the build backend) | MIT |
| Gradle `maven-publish` and `signing` | Apache-2.0: core plugins bundled in the Gradle distribution, not downloaded; `signing` uses the BouncyCastle `bcpg` and `bcprov` jars of that distribution (MIT-style) |

They bring their own dependencies, installed in a throwaway virtual environment. All are MIT, BSD, Apache-2.0 or ISC-style except three that are not on the permissive list of 0027 and are named here rather than passed over:

- `certifi` (through `requests`, through `twine`) and `pathspec` (through `hatchling`) are **MPL-2.0**, a file-level copyleft. They are used unmodified as installed, and nothing of them is distributed, so its source-offer terms are not engaged.
- `docutils` (through `readme-renderer`, through `twine`) is declared public domain, BSD-2-Clause, the Python licence and GPL-3.0. The only GPL file in it is an Emacs editor file (`tools/editors/emacs/rst.el`) that is not in the installed package.

The reasoning is that the policy protects what Ostrel ships and what a user must comply with, and a tool that is not in any artefact does neither. This is a decision for the packaging scripts only: a tool that became part of a published artefact would fall under 0027 again, and the artefact checks would show it. `cargo-deny`, the Java licence check and the npm lockfile are unchanged and still cover the dependencies of the product.
