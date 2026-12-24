# 1056. A release is approved once, by an `approve` job in `release-approval`, and the `release` environment holds secrets without reviewers

- Status: Accepted. Amends [0907](0907-publishing-secrets-live-in-a-protected-release-environment-and-oidc-replaces-a-secret-wherever-a-registry-allows-it.md): the required reviewers move off the `release` environment. Amended by [1402](1402-the-push-of-a-version-tag-is-the-approval-of-a-release-and-the-approve-job-is-dropped.md)
- Date: 2026-12-21

## Context

[ADR 0907](0907-publishing-secrets-live-in-a-protected-release-environment-and-oidc-replaces-a-secret-wherever-a-registry-allows-it.md) put the publishing jobs in the environment `release` with required reviewers. GitHub asks the reviewers per job as each becomes pending, and the publishing jobs are serialized by `needs` in ascending order of irreversibility ([0914](0914-a-release-publishes-to-four-registries-in-a-fixed-order-and-a-version-already-published-is-skipped-where-the-registry-can-say-so-and-fails-loudly-where-it-cannot.md)), so the first release asked its one reviewer for seven clicks, each arriving only when the job before it finished. Seven approvals of one decision add waiting, not scrutiny: the reviewer decides once whether the tag releases, and the environment cannot be left reviewer-less without losing the human gate. The jobs cannot leave the environment either: the trusted publishers of crates.io and npm accept this workflow only with the environment claim `release`, and Maven Central's four secrets live in it.

## Decision

The human gate is **one job, `approve`**, in its own environment **`release-approval`** — the only environment with required reviewers, with the same `v*` **Tag** deployment rule and prevent-self-review off. The job is tag-gated, holds no secret, no permission and no step but a line of output, so the click grants nothing but the go-ahead. `preflight` needs `approve`, and everything that publishes descends from `preflight`, so one approval gates the whole release. The environment `release` keeps the secrets, the OIDC claim the trusted publishers check and the `v*` Tag rule, and has **no required reviewers**. The workflow tests pin the shape: `approve` in `release-approval`, tag-gated, secretless, needed by `preflight`, and not one of the `release`-environment jobs.

## Consequences

A release asks its reviewer once, before anything irreversible, instead of seven times during it. The maintainer configures two environments instead of one: reviewers on `release-approval`, secrets on `release`. What is lost is the option to stop between registries by withholding the next click; stopping mid-release is now cancelling the run, and repairing a part-published version stays as written in the operations guide. A workflow change that routes a publishing job around `preflight` would bypass the gate, which is why the test asserts the `needs` edge rather than the job's existence alone.
