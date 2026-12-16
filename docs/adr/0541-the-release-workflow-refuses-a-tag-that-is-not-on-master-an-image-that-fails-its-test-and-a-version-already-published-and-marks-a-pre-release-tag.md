# 0541. The release workflow refuses a tag that is not on master, an image that fails its test and a version already published, and marks a pre-release tag

- Status: Accepted. Amends [0534](0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md). Amended by [0560](0560-the-tag-check-of-a-release-refuses-only-a-tag-the-registry-says-exists-and-a-package-that-does-not-exist-yet-is-free.md)
- Date: 2026-12-16

## Context

The release workflow of ADR 0534 built and pushed the image without testing it, trusted that the tagged commit had passed a pull request, published before it created the release, and treated a tag such as `v1.2.3-rc1` as a final release. "Re-run all jobs" rebuilt the binaries, which are not bit-reproducible, and pushed the same tag again under a different digest.

## Decision

Before anything is built or pushed the workflow checks that the tagged commit is an ancestor of `origin/master` (a full-depth checkout and `git merge-base --is-ancestor`). The `image` job builds the image for the runner's architecture with `scripts/image.sh` and runs `scripts/image-test.sh` on it before the buildx setup and the push. `scripts/require-free-image-tag.sh` then asks the registry for the version tag and fails if it exists, or if the answer is anything but "not found": a published version is immutable, so a rerun of everything fails loudly instead of replacing a digest. A tag with a part after the version (`-rc1`) creates the GitHub release with `--prerelease`.

## Consequences

A partial failure is repaired by "Re-run failed jobs" only, which reruns `release` on the same artefact; this belongs in the maintainer notes. The registry's wording for an unpublished tag is matched on `not found`, `NAME_UNKNOWN` or `MANIFEST_UNKNOWN`; a first push to a package that does not exist yet may answer otherwise and fail until the script learns that wording. The workflow has not run: it is checked by `actionlint` and `shellcheck` and its scripts by hand with a stand-in `docker`.
