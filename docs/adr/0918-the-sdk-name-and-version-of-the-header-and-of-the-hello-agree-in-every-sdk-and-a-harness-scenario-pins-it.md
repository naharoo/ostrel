# 0918. The SDK name and version of the header and of the Hello agree in every SDK, and a harness scenario pins it

- Status: Accepted
- Date: 2026-12-19

## Context

Every rpc carries `ostrel-sdk: <name>/<semver>` and the Session's `Hello` carries `sdk` and `sdk_version`. A node reads both, applies the support window to the one and records the other on the registration, and requires the `Hello` and the metadata to agree before a Session opens ([ADR 0383](0383-a-registration-carries-the-sdk-its-session-declared-and-a-listing-filters-by-node.md)). Three ports can each get it right in the unit tests of their own and disagree with the node.

## Decision

Every SDK sends the same name and version in the `ostrel-sdk` metadata of each rpc and in the `Hello` of its Session. The names are `ostrel-rust`, `ostrel-java`, `ostrel-ts` and `ostrel-python`; the version is the package version of [ADR 0913](0913-the-sdks-share-one-version-line-taken-from-the-workspace-version-and-a-script-checks-every-manifest.md). A scenario of the conformance harness (package 9b) asserts the agreement for every SDK and every rpc kind, with an SDK stamped at a version the scenario names, which is also how [ADR 0902](0902-sdk-unsupported-and-the-support-window-are-proven-from-an-embedded-node-that-drives-foreign-fixture-processes-and-cross-release-interop-waits-for-real-releases.md) stamps one.

## Consequences

A port that sends two different versions fails a scenario, not a customer.
