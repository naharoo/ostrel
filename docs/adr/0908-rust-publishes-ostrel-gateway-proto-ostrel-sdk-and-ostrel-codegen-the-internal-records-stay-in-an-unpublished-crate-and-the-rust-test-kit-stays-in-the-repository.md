# 0908. Rust publishes ostrel-gateway-proto, ostrel-sdk and ostrel-codegen, the internal records stay in an unpublished crate, and the Rust test kit stays in the repository

- Status: Accepted
- Date: 2026-12-19

## Context

M9 publishes the SDKs of four languages. The workspace sets `publish = false` ([`Cargo.toml`](../../Cargo.toml)). `ostrel-sdk` depends on `ostrel-proto` by path, so it can be published only if the crate it names is; `ostrel-proto` today holds the gateway and options protos, the identifiers and the descriptor canonicalisation the SDK and the codegen use, **and** the internal records (`ostrel/internal/v1/records.proto`, "not a public contract") the Backend stores, which the nodes' crates read and write. Publishing it as it is would make the internal records public API, and splitting them out after the first publish would break every real consumer; before the first publish nothing and nobody depends on the shape, which is the only time the split is free. Its build script also reads `../../proto`, outside the crate, so `cargo package` of it fails. The `prost_build` service generator hook of [§30.8](../spec/30-sdks-codegen.md) lives in `ostrel-codegen`, which depends on `ostrel-proto`. The Rust test kit, `ostrel-testkit`, links the whole node (its feature `node` pulls the `ostrel` crate and every crate under it), so publishing it means publishing every crate of the workspace.

## Decision

- **`ostrel-proto` is split.** A new crate **`ostrel-gateway-proto`** is public and carries everything the SDK and the codegen use: the `ostrel` options protos and the `ostrel.gateway.v1` protos with their generated types, the identifiers of calls and registrations, the descriptor canonicalisation and content hash, the op options, the detail codes and the reserved metadata. The internal types (timestamps, node and DEK identifiers, frame bounds) do not belong to it: they live in an unpublished crate and no published crate exports them ([1020](1020-ostrel-gateway-proto-holds-the-published-protocol-and-ostrel-proto-only-the-internal-records-and-takes-the-gateway-types-from-it.md)). The crate **`ostrel-proto`** stays, unpublished, and holds the `ostrel.internal.v1` records, their field-number lock and their tests; it depends on `ostrel-gateway-proto` for the types its records import (the generated records name them through the gateway crate). Reading the code showed no better line: everything that is not a record is used by the SDK or the codegen, and the records are used by the nodes' crates alone.
- **The published crate packages its protos inside itself.** Its build reads proto files that are in the crate, not `../../proto`, so that `cargo package` and a build from the registry see the same files; the repository keeps one copy of each file, and which way round that is arranged (the files live in the crate and `proto/` points to them, or the reverse) is the packaging work's choice, as long as nothing is copied by hand.
- **Rust publishes three crates: `ostrel-gateway-proto`, `ostrel-sdk` and `ostrel-codegen`**, each with `publish = true`, a description, a repository, a licence and a readme. The rest of the workspace keeps `publish = false`.
- Every crate names the crate whose types it uses; there is no facade in `ostrel-proto` that re-exports the gateway crate, so the dependency rules show which crates touch the internal records. The change to `docs/architecture/dependency-rules.toml` is the maintainer's to approve.
- **Package 9h carries all of this out** (the split, the repointing of the workspace's imports, the packaging, the metadata and the dry run of `cargo package`); this ADR records the decision and changes no code.
- The **Rust test kit stays in the repository, unpublished**. [§30.10](../spec/30-sdks-codegen.md) and M9's scope in [§31](../spec/31-milestones.md) say so: four SDK runtimes are published (Rust, Java, TypeScript, Python), and three container-based test kits (Java, TypeScript, Python). A Rust user tests against a container with the SDK as it is, or against the image.

## Consequences

No internal record is ever public API, and the split costs nothing now that would cost every consumer later. The workspace's imports change once, mechanically, in 9h, and the dependency rules gain a crate. The count in the spec is true. A Rust user has no embedded node in a crate; the cost is the dependency of every crate the node needs.

## Alternatives considered

- **Publish `ostrel-proto` whole.** The internal records become public API on the first publish, and removing them later is a breaking change for real consumers.
- **Publish every crate.** About thirty crates become public API to maintain, to serve one test helper.
- **A facade in `ostrel-proto` that re-exports the gateway crate.** It spares the workspace its mechanical import change and hides which crates use the internal records.
- **A container-based Rust test kit.** A fourth kit to maintain; it can be added later by a decision.
