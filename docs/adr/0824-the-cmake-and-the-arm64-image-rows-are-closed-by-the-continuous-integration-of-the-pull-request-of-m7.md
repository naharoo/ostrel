# 0824. The `cmake` and the arm64 image rows are closed by the continuous integration of the pull request of M7

- Status: Accepted
- Date: 2026-12-19

## Context

Two rows of `DEFERRED.md` waited for a run nobody had seen: that the runner has `cmake`, which `aws-lc-sys` needs to build `just dist` with `aws-kms` for the musl targets, and that the arm64 image runs under emulation on an amd64 runner. The pull request of M7 (merged on 2026-12-18) ran both.

## Decision

- Run `50246761752` of the `release` workflow on that pull request shows both. Its `binaries` job built `aws-lc-sys` with `cmake` in `just dist` and finished; its `image-test` job installed `qemu` for arm64, built `ostrel:release-test-arm64`, started it on `linux/arm64`, found it ready and drained it on `SIGTERM` with exit code 0 (`image-test: ok (ostrel:release-test-arm64, uid 65532, ready, drained on SIGTERM with exit 0)`). The `ci` run of the same pull request (`50246761866`) passed `ready`, both `kind-acceptance` versions, `coverage` and the three `e2e` partitions.
- The two rows are deleted. A later run that fails for the same reason is a defect in the workflow, not an open question.

## Consequences

The release workflow's build and its emulated image test are shown by a green run, not by a belief. The steps that publish are the subject of [ADR 0823](0823-the-publishing-steps-of-the-release-workflow-are-first-run-by-the-first-tag-and-that-is-by-design.md).
