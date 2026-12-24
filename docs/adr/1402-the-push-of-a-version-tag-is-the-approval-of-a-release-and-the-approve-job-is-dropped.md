# 1402. The push of a version tag is the approval of a release, and the `approve` job is dropped

- Status: Accepted. Amends [1056](1056-a-release-is-approved-once-by-an-approve-job-in-release-approval-and-the-release-environment-holds-secrets-without-reviewers.md)
- Date: 2026-12-24

## Context

[ADR 1056](1056-a-release-is-approved-once-by-an-approve-job-in-release-approval-and-the-release-environment-holds-secrets-without-reviewers.md) made one click the human gate of a release: an `approve` job in the environment `release-approval`, the only environment with required reviewers, which `preflight` needs. The maintainer, who pushes the tag and is the only reviewer, clicks on a decision already taken by pushing it. Everything the click guarded is covered mechanically: `just release` refuses anything but a clean, up-to-date `master` with an unspent tag, the workflow validates the tag (on `master`, equal to the workspace version), the checks after the release verify what each registry serves, and a bad release is repairable as "Repairing a failed release" of the operations guide describes.

## Decision

- The tag push is the approval. The `approve` job is removed from `release.yml` and from the `needs` of `preflight`; no publication keeps a gate, Maven Central included.
- The environment `release` stays on the publishing jobs exactly as it is: it holds the four Maven secrets and the claim the trusted publishers check, and it has no reviewers. No other job, ordering or secrets handling changes.
- The environment `release-approval` is retired. The maintainer deletes it in the repository settings after this change merges; nothing in the repository refers to it.
- The workflow test that pinned the `approve` job now asserts the opposite: no `approve` job, no `approve` in the `needs` of `preflight`, no reference to `release-approval`.

## Consequences

A tag release runs end to end. The option to stop is cancelling the run, as it already was after 1056. A tag pushed by mistake is caught by what `just release` refuses before it, not by a reviewer after it; a tag pushed by anyone able to push tags starts a release, so the tag ruleset of the release setup (tags matching `v*` restricted to the maintainer) is now the only access control on starting one.
