# 1599. A release is approved once, by an `approve` job in `release-approval`, again

- Status: Accepted. Amends [1402](1402-the-push-of-a-version-tag-is-the-approval-of-a-release-and-the-approve-job-is-dropped.md): the `approve` job it dropped returns, and [1056](1056-a-release-is-approved-once-by-an-approve-job-in-release-approval-and-the-release-environment-holds-secrets-without-reviewers.md) holds again
- Date: 2026-12-27

## Context

[ADR 1402](1402-the-push-of-a-version-tag-is-the-approval-of-a-release-and-the-approve-job-is-dropped.md) made the push of a tag the whole approval of a release, which leaves the repository ruleset on the tags matching `v*` as the only control on starting a release that publishes to five registries and cannot be undone on one of them. The maintainer decided on 2026-12-27 to keep exactly one manual approval, before anything publishes, and no other: the seven approvals of [ADR 0907](0907-publishing-secrets-live-in-a-protected-release-environment-and-oidc-replaces-a-secret-wherever-a-registry-allows-it.md) were waiting, and the none of 1402 left no control but the ruleset.

## Decision

- An `approve` job returns to `release.yml`, in the environment `release-approval`: tag-gated, `permissions: {}`, no secret, no checkout, no `needs`, one step that says what the approval means. `preflight` needs it besides what it already needs, and everything that publishes descends from `preflight`, so one click gates the whole publish chain. No other job, ordering or secrets handling changes.
- The environment `release-approval` has the maintainer as its only required reviewer, the `v*` Tag deployment rule and no secret. The environment `release` has no required reviewers and keeps the four Maven secrets, the `v*` Tag rule and its name, which the trusted publishers of crates.io, npm and PyPI pin.
- The workflow test asserts the shape: `approve` in `release-approval`, tag-gated, without permission, secret, `needs` or action, needed by `preflight`, not one of the `release`-environment jobs, and the only job in an environment other than `release`.

## Consequences

A release asks its reviewer once, at the start of the run and before `preflight`, and a reviewer who declines stops it before a version number is spent. Stopping between registries stays cancelling the run. The reviewer of `release-approval` lives in the repository settings, not in the repository: removing it silently reduces the gate to the tag ruleset again, which the operations guide says.
