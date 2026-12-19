# 0919. The release workflow can be run by hand as a dry run

- Status: Accepted
- Date: 2026-12-19

## Context

The release workflow runs on a tag, on a push to master and on a pull request, and proves everything up to the publishing steps ([ADR 0823](0823-the-publishing-steps-of-the-release-workflow-are-first-run-by-the-first-tag-and-that-is-by-design.md)). The maintainer's sequence is to merge, create the registries and namespaces, and push the first tag; between the merge and the tag they want to run every publishing path, the image's included, without a tag.

## Decision

`release.yml` gains a `workflow_dispatch` trigger with a dry-run mode: run by hand, it executes every build, dry-run, local-registry and install step the pull request runs and the publishing steps in their dry-run form (the registry's own `--dry-run` or no-publish equivalent; the image's multi-arch build without the push), against a branch the maintainer chooses. It holds no registry credential and publishes nothing: a manual run cannot take a version. The real publish stays tag-gated. Package 9h builds it.

## Consequences

The maintainer can see every publishing path green on the merged branch before the first tag, which does not make the first tag's registry-side checks (a name, a namespace, a credential) unnecessary.
