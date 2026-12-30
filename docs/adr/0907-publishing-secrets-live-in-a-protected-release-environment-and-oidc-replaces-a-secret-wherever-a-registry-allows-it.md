# 0907. Publishing secrets live in a protected release environment, and OIDC replaces a secret wherever a registry allows it

- Status: Accepted. Amended by [1024](1024-crates-io-npm-and-pypi-are-published-by-trusted-publishing-and-the-first-version-of-each-package-is-published-by-hand-at-0-0-1.md) and [1056](1056-a-release-is-approved-once-by-an-approve-job-in-release-approval-and-the-release-environment-holds-secrets-without-reviewers.md): the required reviewers move to `release-approval`. Amends [0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md)
- Date: 2026-12-19

## Context

[ADR 0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md) fixed that the release workflow's only credential is `GITHUB_TOKEN`. Four more registries need credentials the repository's token is not: Maven Central needs a Central Portal token and a signing key with its passphrase; crates.io, npm and PyPI take the OIDC token of the job (trusted publishing); crates.io and npm can configure it only on a package that exists, PyPI accepts a pending trusted publisher for a project that does not.

## Decision

The jobs that publish to a registry run in a GitHub **environment named `release`**, configured by the maintainer with required reviewers, and hold the secrets of that environment and no others. Three of the four registries (crates.io, npm, PyPI) take the OIDC token of the job, so those jobs hold `id-token: write` and no secret; Maven Central takes none, so the environment holds its four secrets and only those ([1024](1024-crates-io-npm-and-pypi-are-published-by-trusted-publishing-and-the-first-version-of-each-package-is-published-by-hand-at-0-0-1.md)). A job has the least permissions otherwise (`contents: read`). The image and the GitHub release keep `GITHUB_TOKEN`. A secret is read by the one step that uses it; the dry runs and the install checks of a pull request hold none (the signing key of a dry run is generated in the job).

The first publication of a crate and of an npm package cannot use trusted publishing, since it is configured on an existing package; it is made by hand at 0.0.1 as 1024 and [`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md) describe.

## Consequences

A tag does not publish without a reviewer's click. ADR 0534's sentence about the only credential is true of the image and the release job and no longer of the workflow.
