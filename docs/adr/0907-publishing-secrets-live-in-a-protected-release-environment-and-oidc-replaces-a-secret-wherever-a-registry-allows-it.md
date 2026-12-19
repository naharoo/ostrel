# 0907. Publishing secrets live in a protected release environment, and OIDC replaces a secret wherever a registry allows it

- Status: Accepted. Amends [0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md)
- Date: 2026-12-19

## Context

[ADR 0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md) fixed that the release workflow's only credential is `GITHUB_TOKEN`. Four more registries need credentials the repository's token is not: Maven Central needs a Central Portal token and a signing key with its passphrase; crates.io and npm accept a token, and their trusted publishing (OIDC) can be set only on a package that exists; PyPI accepts a pending trusted publisher for a project that does not exist yet and needs no secret.

## Decision

The jobs that publish to a registry run in a GitHub **environment named `release`**, configured by the maintainer with required reviewers, and hold the secrets of that environment and no others. A job holds `id-token: write` only where its registry's trusted publishing is configured (PyPI first; the others once their package exists), and the least permissions otherwise (`contents: read`). The image and the GitHub release keep `GITHUB_TOKEN` and their own jobs. A secret is read by the one step that publishes; the dry runs and the install checks of a pull request hold none (the signing key of a dry run is generated in the job).

The first publication of a crate and of an npm package may need a token, since trusted publishing is configured on an existing package; the maintainer removes it from the environment once trusted publishing is set, which [`docs/milestones/M9.md`](../milestones/M9.md) lists.

## Consequences

A tag does not publish without a reviewer's click. ADR 0534's sentence about the only credential is true of the image and the release job and no longer of the workflow.
