# 0823. The publishing steps of the release workflow are first run by the first tag, and that is by design

- Status: Accepted
- Date: 2026-12-19

## Context

The pull request run of `release.yml` builds both binaries, checks the release build's reported features and tests the image of each architecture; the steps that publish (the login to `ghcr.io`, `require-free-image-tag.sh`, the multi-arch push, `gh release create`) run only on a tag. The pull request of M7 ran the first part: the `binaries` and `image-test` jobs finished successfully and the `image` and `release` jobs were skipped. A row of `DEFERRED.md` kept "the first real tag run has not happened".

## Decision

- A step that publishes cannot be proven without publishing, so no change before the first tag proves it. The first tag is the first run of those steps and a fix it asks for is a fix of the workflow, made by the maintainer who tags.
- The line that says so stays in `docs/guide/operations.md`, under "Before a release is tagged", where the person who tags reads it. The row is deleted.

## Consequences

A release can stop at its publishing steps on the first tag, with the binaries and both images already proven. The image job refuses a version already published (`require-free-image-tag.sh` runs before the push), and the release job needs the image job, so a failure of the image's push leaves no release; a failure of `gh release create` after a successful push leaves an image without its release, which the person who tags sees in that run.

## Alternatives considered

- A tag on a fork or a scratch repository to run the steps once: it proves the workflow of another repository, with another `GITHUB_TOKEN` and another registry.
