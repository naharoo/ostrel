# 1021. A publication is built and its contents checked against the release before anything is sent, and the checks reach no registry

- Status: Accepted. Amends [0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md). Amended by [1026](1026-a-deployment-carries-the-artefacts-of-a-release-and-not-gradle-s-index-of-the-staging-repository.md)
- Date: 2026-12-19

## Context

[ADR 0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md) made the tag publish the image and the binaries; [ADR 0907](0907-publishing-secrets-live-in-a-protected-release-environment-and-oidc-replaces-a-secret-wherever-a-registry-allows-it.md) put secrets in the `release` environment, and [ADR 0919](0919-the-release-workflow-can-be-run-by-hand-as-a-dry-run.md) added the run by hand. A dry run that only exits zero does not show that the package holds the right files.

## Decision

Every pull request, push to master and run by hand builds each package as its registry would hold it (`cargo package`, `npm pack`, Gradle to a file repository, `python -m build` with `twine check --strict`, the image as an OCI archive) and `scripts/release/artefacts.py` checks name, version equal to the workspace version, licence metadata, the files a package carries and those it must not, and for Maven sources and javadoc jars, signatures, checksums and POM fields. Each artefact is then installed into a clean consumer, which loads it: the npm tarballs are imported, the wheel is imported in a fresh virtual environment, and the Maven artefacts are resolved by a Gradle project that must find both Ostrel jars on its runtime classpath. No consumer calls an operation — [ADR 0904](0904-the-publication-of-each-sdk-is-proven-by-dry-runs-and-a-local-registry-on-every-pull-request-and-the-real-registries-by-the-first-tag.md) says what that leaves unproven — and the crates are packaged and compiled rather than installed from a registry, local or real. Maven artefacts are signed with a key made for the run; the real key never enters a dry run. A run by hand also asks each registry, read-only, whether the version is free, the same, or different (`plan`). A workflow test fails if a job outside a tag push holds an environment, a secret or a write, if any workflow mints a token or names a secret it should not, and if a publication is out of order; the publish scripts refuse any run that is not the push of `v<workspace version>`.

## A release publishes every target, always

There is one version for the whole repository, and every release publishes every artefact: the image, the binaries, three crates, two npm packages, the Python package and two Maven artefacts. There is no per-package change detection, no skip-if-unchanged, no per-package version and no `workflow_dispatch` input. One pin across four languages, built and tested together, is the point: an SDK that is not rebuilt at a release would still be installable beside a newer gateway crate. A release therefore costs a version number across all five targets whatever changed. A target cannot fail for being unchanged: no trigger filters by path, a releasing job's only condition is the tag, the only skippable step is the one that skips a version a registry holds with the very same files, and the workflow test fails on each of these.

## The order, and why

The jobs run `preflight`, `maven-validate`, `image`, `pypi`, `npm`, `crates-io`, `maven-central`, then `release` and `published`, each needing the one before, in ascending order of irreversibility: Maven Central can never delete a version; crates.io can only yank one; npm can unpublish within 72 hours; PyPI and ghcr can delete. A failure is therefore met where it costs least.

- `preflight` publishes, stages and creates nothing, but it does mint short-lived tokens: crates.io's (revoked at once) and one of npm's per package. Each registry accepts this workflow's OIDC token (crates.io and npm), the crates and packages exist, the Central Portal accepts its token, and the signing key signs with its real passphrase.
- `maven-validate` builds and signs the Maven artefacts with the release key and uploads them to Central as `USER_MANAGED`, which validates them without publishing; the signed files are kept.
- `maven-central`, the very last step, publishes that validated deployment by its id, and holds no key; the kept files only decide whether Central already holds the content.
- Every job in this chain, the image included, runs in the environment `release` and so waits for its reviewer.

## What is published is what was checked

The image is built from the binaries the run checked; PyPI and npm publish the files the run built and checked; Maven publishes the deployment that was validated from the files that were kept. The crates are the exception: `cargo publish` packs again, so the publishing job compares what the registry then serves with the crate the run checked and fails if they differ. `cargo publish --locked --no-verify` skips the second compile, which the dry run already did, so no dependency's build script runs in a job that holds a registry token; with trusted publishing there is no stored token at all ([1024](1024-crates-io-npm-and-pypi-are-published-by-trusted-publishing-and-the-first-version-of-each-package-is-published-by-hand-at-0-0-1.md)).

## Consequences

The dry run cannot prove a registry's acceptance: names, namespaces, credentials and policy are first tried by the tag, and the preflight tries them before any version is spent. Repairing a release is written once in [`docs/guide/operations.md`](../guide/operations.md#repairing-a-failed-release).

**Maven Central is the least proven path.** Its Portal API calls (upload as `USER_MANAGED`, status, publish a validated deployment) are written from its documentation and have met only stand-ins; the bundle layout is checked offline against the documented requirements (the files, the checksums and signatures, the POM fields) and nothing more. This is accepted rather than fixed with more offline checks: Central's own validation runs early, before anything irreversible, which is the structural answer and better than re-implementing its rules, so the least proven path is nonetheless the safest ordered one. The npm check after publishing installs and imports the packages' entry points only, which shows they load and not that they work. The post-publication check reads the real registries and can therefore first run after the tag, but what it does when a registry does not serve the version is proven offline, against stand-ins that fail the way each tool does: each of its four steps fails the script, names the step it gave up on, and claims nothing for the steps after it (`scripts/release/check-published-test.sh`). The image dry run has never run on GitHub.

## Build tools fetched at release time

[ADR 0027](0027-licensing-and-dependency-policy.md) lists the licences a dependency of the product may have. The packaging scripts also fetch tools that are never linked into a crate, package or image and never shipped to a user: they run on the release runner and in the dry run, and none of the dry runs holds a secret. Two steps of a release hold the signing key and its passphrase: the Gradle build in `maven-validate`, where the key reaches Gradle's `signing` plugin and BouncyCastle (the third-party code there is the Gradle distribution, pinned by checksum, and the plugins Gradle resolves from Maven Central, whose versions are immutable but which carry no dependency verification), and the preflight, which imports the key into a temporary gpg keyring on the runner's disk (mode 0700, with a gpg-agent) to sign a file with its real passphrase, and removes the directory afterwards. The preflight holds the key because a key that cannot sign is the failure it exists to find before a version number is spent; the runner is ephemeral. `maven-central` holds only the Portal token.

| Tool | Licence |
|---|---|
| `build` | MIT |
| `twine` | Apache-2.0 |
| `hatchling` (the build backend) | MIT |
| Gradle `maven-publish` and `signing` | Apache-2.0: core plugins bundled in the Gradle distribution, not downloaded; `signing` uses the BouncyCastle `bcpg` and `bcprov` jars of that distribution (MIT-style) |

They bring their own dependencies, installed in a throwaway virtual environment from `scripts/release/python-tools.lock` (made by `lock-python-tools.sh`), which pins `build`, `twine`, `hatchling` and every dependency by hash (`pip --require-hashes --only-binary`, and the build runs without isolation so that `hatchling` comes from the lock too): OIDC removes the credential but would not stop a compromised build tool from altering the artefact PyPI then accepts, so the tools of the job that produces it are as pinned as its actions. The files PyPI will receive are uploaded as an artefact straight after that build, before `install-python.sh` runs, since that script upgrades pip and resolves the test kit's dependencies unpinned and must not be able to alter them; a workflow test pins the order. `pip` itself is the one the Python of the runner bundles. All are MIT, BSD, Apache-2.0 or ISC-style except three that are not on the permissive list of 0027 and are named here rather than passed over:

- `certifi` (through `requests`, through `twine`) and `pathspec` (through `hatchling`) are **MPL-2.0**, a file-level copyleft. They are used unmodified as installed, and nothing of them is distributed, so its source-offer terms are not engaged.
- `docutils` (through `readme-renderer`, through `twine`) is declared public domain, BSD-2-Clause, the Python licence and GPL-3.0. The only GPL file in it is an Emacs editor file (`tools/editors/emacs/rst.el`) that is not in the installed package.

The reasoning is that the policy protects what Ostrel ships and what a user must comply with, and a tool that is not in any artefact does neither. This is a decision for the packaging scripts only: a tool that became part of a published artefact would fall under 0027 again, and the artefact checks would show it. `cargo-deny`, the Java licence check and the npm lockfile are unchanged and still cover the dependencies of the product.
