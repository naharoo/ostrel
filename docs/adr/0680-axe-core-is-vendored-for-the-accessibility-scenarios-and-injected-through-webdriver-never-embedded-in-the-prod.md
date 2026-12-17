# 0680. axe-core is vendored for the accessibility scenarios and injected through WebDriver, never embedded in the product

- Status: Accepted
- Date: 2026-12-17

## Context

The accessibility check runs axe-core on every page in Firefox. Fetching it at test time would make the tests depend on the network and on a moving file.

## Decision

axe-core 4.14.1 (licence MPL-2.0, sha256 `29348999450cdf2849a8e70b7912fc2da85a849da39c0d0d5394f51d4a9ed95c`) is kept under `crates/ostrel-e2e/assets/axe-core/` with its licence, and a unit test checks the digest. The browser client injects it into the page; the product never serves or includes it.

## Consequences

MPL-2.0 file-level terms apply to the vendored file only. Updating axe is one file and one digest.
