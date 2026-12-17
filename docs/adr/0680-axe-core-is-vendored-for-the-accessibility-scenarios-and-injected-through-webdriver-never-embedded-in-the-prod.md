# 0680. axe-core is vendored for the accessibility scenarios and injected through WebDriver, never embedded in the product

- Status: Accepted
- Date: 2026-12-17

## Context

The accessibility check runs axe-core on every page in Firefox. Fetching it at test time would make the tests depend on the network and on a moving file.

## Decision

axe-core 4.14.1 (licence MPL-2.0, sha256 `29348999450cdf2849a8e70b7912fc2da85a849da39c0d0d5394f51d4a9ed95c`) is kept under `crates/ostrel-e2e/assets/axe-core/` with its licence, and a unit test checks the digest. The browser client injects it into the page; the product never serves or includes it.

## Consequences

MPL-2.0 file-level terms apply to the vendored file only. Updating axe is one file and one digest.

## Amendment (round F1)

The file is included by the e2e test binary (`crates/ostrel-e2e/tests/e2e/axe.rs`) and handed to `Browser::axe`, not compiled into the `ostrel-e2e` library: that library is a normal target other crates depend on, and `cargo deny` sees none of an included file's licence. MPL-2.0 is not in `deny.toml`'s allow list; the maintainer is asked to approve the vendored file's licence explicitly in the pull request.

## Amendment (round F2)

`Browser::axe_report` also gives the rules axe could not decide (`incomplete`). The accessibility scenario fails on any of them except the two it names with their reasons: the avatar's text on a gradient whose both stops hold white above 4.5:1, and the details of an audit event.
