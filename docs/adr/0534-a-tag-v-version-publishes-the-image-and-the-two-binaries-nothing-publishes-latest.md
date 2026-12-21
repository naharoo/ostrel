# 0534. A tag v<version> publishes the image and the two binaries; nothing publishes latest

- Status: Accepted. Amended by [1021](1021-a-publication-is-built-and-its-contents-are-checked-against-the-release-before-it-is-sent-and-the-checks-reach-no-registry.md), [0541](0541-the-release-workflow-refuses-a-tag-that-is-not-on-master-an-image-that-fails-its-test-and-a-version-already-published-and-marks-a-pre-release-tag.md), [0907](0907-publishing-secrets-live-in-a-protected-release-environment-and-oidc-replaces-a-secret-wherever-a-registry-allows-it.md)
- Date: 2026-12-15

## Context

The milestone decision on the release says the maintainer alone pushes the version tag and the pull request proves the same build without publishing. Open: what a tag publishes, under which names, and whether `latest` moves.

## Decision

A tag `v<version>` whose version equals the workspace version publishes the multi-arch image `ghcr.io/naharoo/ostrel:<version>` and a GitHub release holding the two binaries and `SHA256SUMS`. No `latest` and no floating minor tag is published: a deployment names a version. A tag that differs from the workspace version stops the workflow before anything is built. The workflow's only credential is `GITHUB_TOKEN`; the job that pushes holds `packages: write`, the job that releases holds `contents: write`, and no other job holds either.

## Consequences

An operator pins an exact version. A convenience tag can be added later by a new decision. A pull request runs the same build and the same image test with nothing pushed.
