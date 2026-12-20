# 1020. ostrel-gateway-proto holds the published protocol, and ostrel-proto only the internal records and takes the gateway types from it

- Status: Accepted. Carries out [0908](0908-rust-publishes-ostrel-gateway-proto-ostrel-sdk-and-ostrel-codegen-the-internal-records-stay-in-an-unpublished-crate-and-the-rust-test-kit-stays-in-the-repository.md)
- Date: 2026-12-19

## Context

[ADR 0908](0908-rust-publishes-ostrel-gateway-proto-ostrel-sdk-and-ostrel-codegen-the-internal-records-stay-in-an-unpublished-crate-and-the-rust-test-kit-stays-in-the-repository.md) decided that the internal records never become public API and that the split is made before the first publish. A published crate may not depend on a path-only crate, and a package may include only files under its own directory.

## Decision

`ostrel-gateway-proto` (`publish = true`) holds the options and gateway protos, the identifiers of calls and registrations, canonicalisation, the content hash, op options, detail codes and reserved metadata. `ostrel-proto` (`publish = false`) holds the `ostrel.internal.v1` records and the field-numbers lock, depends on the gateway crate and compiles with `extern_path` so the gateway and options types are the gateway crate's. The two published protos are files of the gateway crate; `proto/ostrel/…` links to them, and `proto/ostrel/internal/` stays where it was. `ostrel-sdk` and `ostrel-codegen` depend on the gateway crate with the exact requirement `=<workspace version>` (`scripts/sdk-versions.sh` checks it, and refuses a caret), so that a published SDK always meets the protocol it was built with. An unpublished crate, `ostrel-values` (foundation layer), holds what must not become public API: `Ts`, `NodeId`, `DekId` and the frame bounds. It defines its identifiers through the gateway crate's `PrefixedId`, whose `sealed` module is public but hidden for that reason; `ostrel-sdk` re-exports an explicit list of identifiers (never the whole module), and the gateway crate's error enums are `#[non_exhaustive]`, which a test pins. Only these three crates are publishable; a test in `xtask` fails if another is.

## Consequences

A descriptor set of the gateway crate holds no internal record, which a test pins. Crates that touch the internal records keep both dependencies.
