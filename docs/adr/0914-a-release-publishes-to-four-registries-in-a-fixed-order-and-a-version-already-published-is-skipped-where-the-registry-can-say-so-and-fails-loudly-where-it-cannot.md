# 0914. A release publishes to four registries in a fixed order, and a version already published is skipped where the registry can say so and fails loudly where it cannot

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0541](0541-the-release-workflow-refuses-a-tag-that-is-not-on-master-an-image-that-fails-its-test-and-a-version-already-published-and-marks-a-pre-release-tag.md) makes a rerun of a release fail when the image tag exists, so a version is immutable. With four more registries a failure after crates.io succeeded and before npm leaves a split release: some packages of a version exist and others do not, and a registry such as crates.io, Maven Central and PyPI never lets a version be replaced.

## Decision

The publish jobs run in a fixed order: the crates, then Maven Central, then npm, then PyPI, then the post-publish check. Each job first asks its registry whether the version exists. Where the registry can say so and the package has the checksum of the artefact built in this run, a version already published **with the same checksum is skipped**, so a rerun repairs a split release; a version that exists with another checksum, or an answer the job cannot read, **fails loudly**. Where a registry cannot say (Maven Central's staging before a release is published, for instance), the job fails loudly and the repair by hand is written in [`docs/guide/operations.md`](../guide/operations.md).

A rerun finishes a split release only when every package already published is skipped as above. When a registry refuses it (a version published with another checksum, a staging repository that cannot be reused), the repair is **a version bump and a new tag**: a version a registry took is never reused, and `require-free-image-tag.sh` already refuses the image of a version that exists.

## Consequences

A split release is either repaired by a rerun that skips what is done or stopped with a message that says what to do by hand. The maintainer is told, before the first tag, that a failed release costs a version number ([`docs/milestones/M9.md`](../milestones/M9.md)).
