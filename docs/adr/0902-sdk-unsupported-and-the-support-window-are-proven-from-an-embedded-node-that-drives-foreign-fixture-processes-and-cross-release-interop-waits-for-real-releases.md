# 0902. SDK_UNSUPPORTED and the support window are proven from an embedded node that drives foreign fixture processes, and cross-release interop waits for real releases

- Status: Accepted
- Date: 2026-12-19

## Context

M9's acceptance asks that SDKs of several versions interoperate across the support window and that an SDK below it is refused `SDK_UNSUPPORTED` in every language. A node judges an SDK against its own version, so at 0.1.0 only an SDK of a lower major is unsupported, and no SDK can name one. [ADR 0745](0745-an-embedded-node-judges-sdks-against-a-release-a-program-names.md) gave an embedded node the seam `Embedding::serving_release`, which [ADR 0808](0808-the-refusal-of-an-sdk-below-the-window-is-shown-through-a-real-node-by-the-seam-s-tests-and-a-contract-is-never-removed.md) chose over any flag of the binary. The seam exists only for a node a Rust program runs inside itself.

## Decision

The support window and `SDK_UNSUPPORTED` are proven from Rust: a test of `ostrel-e2e` embeds a node that serves a chosen release and starts the fixture process of each language against it, each fixture built with its SDK stamped at a version the test names (the name and the version go in the `ostrel-sdk` metadata and in the `Hello`, which must agree, [ADR 0918](0918-the-sdk-name-and-version-of-the-header-and-of-the-hello-agree-in-every-sdk-and-a-harness-scenario-pins-it.md)). Each language answers with the typed refusal; a version inside the window is served; one in the deprecated band is served and reports `DEPRECATED`. No flag is added to `ostrel serve` or `ostrel dev`.

This is a proof of the window's enforcement with builds of one source stamped at different versions. It is not a proof that an SDK of release N−4 built from its own source speaks to a node of release N: that needs real releases, and none exists. The decision therefore adds a post-release job (run after a tag, on the published packages) that installs the SDKs of the four previous minors where they exist and runs the same fixtures against the published image; it is a job of the release workflow and reports plainly when fewer than five releases exist.

## Consequences

The acceptance clause is shown in every language without a new seam in the binary. The statement about N−1 to N−4 stays honest: it is shown by stamping now and by real packages when real packages exist.

## Alternatives considered

- **Bump the workspace version.** It moves the whole product to make one test possible, and it is a decision of the maintainer, not of a test.
- **A dev-only flag to set the release.** Rejected for the reasons of ADR 0808.
