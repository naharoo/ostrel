# 0914. A release publishes to four registries in a fixed order, and a version already published is skipped where the registry can say so and fails loudly where it cannot

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0541](0541-the-release-workflow-refuses-a-tag-that-is-not-on-master-an-image-that-fails-its-test-and-a-version-already-published-and-marks-a-pre-release-tag.md) makes a rerun of a release fail when the image tag exists, so a version is immutable. With four more registries a failure after crates.io succeeded and before npm leaves a split release: some packages of a version exist and others do not, and a registry such as crates.io, Maven Central and PyPI never lets a version be replaced.

## Decision

The publish jobs run in ascending order of irreversibility, after a preflight, in the order and for the reasons [1021](1021-a-publication-is-built-and-its-contents-are-checked-against-the-release-before-it-is-sent-and-the-checks-reach-no-registry.md) gives: image, PyPI, npm, crates.io, Maven Central, then the post-publish check. Each job first asks its registry whether the version exists. Where the registry can say so and the package has the checksum of the artefact the release checked, a version already published **with the same checksum is skipped**; a version that exists with another checksum, or an answer the job cannot read, **fails loudly**.

How a failed release is repaired is written once, in [`docs/guide/operations.md`](../guide/operations.md#repairing-a-failed-release): re-run the failed jobs, never all of them, and bump the version only when the fix needs a commit.

## Consequences

A split release is either completed by re-running its failed jobs, which skip what is done, or stopped with a message that says what differs. The maintainer is told, before the first tag, that a release always costs a version number across all five targets ([`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md)).
