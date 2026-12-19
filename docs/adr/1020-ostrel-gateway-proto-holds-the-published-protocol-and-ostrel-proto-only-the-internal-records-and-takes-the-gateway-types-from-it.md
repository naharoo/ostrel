# 1020. ostrel-gateway-proto holds the published protocol, and ostrel-proto only the internal records and takes the gateway types from it

- Status: Accepted. Carries out [0908](0908-rust-publishes-ostrel-gateway-proto-ostrel-sdk-and-ostrel-codegen-the-internal-records-stay-in-an-unpublished-crate-and-the-rust-test-kit-stays-in-the-repository.md)
- Date: 2026-12-19

## Context

[ADR 0908](0908-rust-publishes-ostrel-gateway-proto-ostrel-sdk-and-ostrel-codegen-the-internal-records-stay-in-an-unpublished-crate-and-the-rust-test-kit-stays-in-the-repository.md) decided that the internal records never become public API and that the split is made before the first publish. A published crate may not depend on a path-only crate, and a package may include only files under its own directory.

## Decision

`ostrel-gateway-proto` (`publish = true`) holds the options and gateway protos, identifiers, canonicalisation, the content hash, op options, detail codes, frame bounds and reserved metadata. `ostrel-proto` (`publish = false`) holds the `ostrel.internal.v1` records and the field-numbers lock, depends on the gateway crate and compiles with `extern_path` so the gateway and options types are the gateway crate's. The two published protos are files of the gateway crate; `proto/ostrel/…` links to them, and `proto/ostrel/internal/` stays where it was. `ostrel-sdk` and `ostrel-codegen` depend on the gateway crate with an exact workspace version (`scripts/sdk-versions.sh` checks it). Only these three crates are publishable; a test in `xtask` fails if another is.

## Consequences

A descriptor set of the gateway crate holds no internal record, which a test pins. Crates that touch the internal records keep both dependencies.
