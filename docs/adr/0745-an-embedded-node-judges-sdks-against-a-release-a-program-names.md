# 0745. An embedded node judges SDKs against a release a program names

- Status: Accepted
- Date: 2026-12-18

## Context

A node takes the release every SDK is judged against from the binary's own version, 0.1.0, and only an SDK of a lower major or of a minor below the window's oldest is `SDK_UNSUPPORTED`. No SDK a client can name is therefore below the window until a release with a minor of at least one exists, so no end-to-end scenario can present one ([`DEFERRED.md`](../DEFERRED.md)).

## Decision

`Embedding::serving_release(release)` has an embedded node judge the SDKs of its callers against `release` instead of the binary's own: a node told 1.0.0 refuses `ostrel-sdk/0.1.0` as an SDK of an earlier line, with `FAILED_PRECONDITION` and the text of `SDK_UNSUPPORTED`, and serves `ostrel-sdk/1.0.0`. The release reaches the one place that builds the support window of a node's listeners. `serve` and `dev` have no way to set it: only a program that runs a node inside itself does.

It is not a cargo feature, which departs from the brief's "feature-gated like `test-clock`" for the reason `Embedding::stopping_at` already gives: a feature would make `cargo nextest run -p ostrel` skip the test that uses it unseen. The seam has the same reach as a feature would, because an embedded node is a dev node with no authentication, which nothing deployed runs.

## Consequences

A scenario of the end-to-end suite can start a node of a later line and call it with the SDK of this build. `ostrel/tests/sdk_window.rs` shows the refusal through the seam and the same call served by a node of the binary's own release; the scenario itself is written by the scenario package of M8.
