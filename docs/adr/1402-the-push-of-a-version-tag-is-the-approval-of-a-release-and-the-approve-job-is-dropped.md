# 1402. The push of a version tag is the approval of a release, and the `approve` job is dropped

- Status: Accepted. Amends [1056](1056-a-release-is-approved-once-by-an-approve-job-in-release-approval-and-the-release-environment-holds-secrets-without-reviewers.md). Amended by [1599](1599-a-release-is-approved-once-by-an-approve-job-in-release-approval-again.md)
- Date: 2026-12-24

## Context

[ADR 1056](1056-a-release-is-approved-once-by-an-approve-job-in-release-approval-and-the-release-environment-holds-secrets-without-reviewers.md) made one click the human gate of a release: an `approve` job in the environment `release-approval`, the only environment with required reviewers, which `preflight` needs. The maintainer, who pushes the tag and is the only reviewer, clicks on a decision already taken by pushing it. Everything the click guarded is covered mechanically: the `binaries` job of the workflow refuses a tag whose commit is not on `master` and a tag that is not the workspace version, `just release` is the procedure that makes a correct tag (it refuses anything but a clean, up-to-date `master` with an unspent tag, locally, so a plain `git push` of a tag skips it), the checks after the release verify what each registry serves, and a bad release is repairable as "Repairing a failed release" of the operations guide describes.

## Decision

- The tag push is the approval. The `approve` job is removed from `release.yml` and from the `needs` of `preflight`; no publication keeps a gate, Maven Central included.
- The environment `release` stays on the publishing jobs exactly as it is: it holds the four Maven secrets and the claim the trusted publishers check, and it has no reviewers. No other job, ordering or secrets handling changes.
- The environment `release-approval` is retired. The maintainer deletes it in the repository settings after this change merges; the workflow no longer refers to it, and what remains of it is the historical ADR 1056 and its index row, and the workflow test that asserts its absence.
- The workflow test that pinned the `approve` job now asserts the opposite: no `approve` job, no `approve` in the `needs` of `preflight`, no reference to `release-approval`.

## Consequences

A tag release runs end to end. The option to stop is cancelling the run, as it already was after 1056. A tag pushed by mistake is caught by the two checks of the `binaries` job (the tagged commit is on `master`, the tag is the workspace version), which run before anything is built or published, not by a reviewer; `just release` makes a correct tag but does not stop a tag pushed around it; a tag pushed by anyone able to push tags starts a release, so the tag ruleset of the release setup (tags matching `v*` restricted to the maintainer) is now the only access control on starting one.
