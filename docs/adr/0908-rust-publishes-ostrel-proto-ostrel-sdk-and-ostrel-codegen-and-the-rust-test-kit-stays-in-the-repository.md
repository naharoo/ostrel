# 0908. Rust publishes ostrel-proto, ostrel-sdk and ostrel-codegen, and the Rust test kit stays in the repository

- Status: Accepted
- Date: 2026-12-19

## Context

M9 publishes the SDKs of four languages. The workspace sets `publish = false` ([`Cargo.toml`](../../Cargo.toml)). `ostrel-sdk` depends on `ostrel-proto` by path, so it can be published only if `ostrel-proto` is; `ostrel-proto`'s build script reads `../../proto`, outside the crate, so `cargo package` of it fails. The `prost_build` service generator hook of [§30.8](../spec/30-sdks-codegen.md) lives in `ostrel-codegen`, which depends on `ostrel-proto`. The Rust test kit, `ostrel-testkit`, links the whole node (its feature `node` pulls the `ostrel` crate and every crate under it), so publishing it means publishing every crate of the workspace.

## Decision

Rust publishes **three crates: `ostrel-proto`, `ostrel-sdk` and `ostrel-codegen`**, each with `publish = true`, a description, repository, licence and readme. `ostrel-proto`'s build is changed to package the proto sources inside the crate, so that `cargo package` and a published build do not read outside it (work of package 9h). The internal records protos (`ostrel/internal/v1/records.proto`) ship as part of the crate and are documented as not public API.

The **Rust test kit stays in the repository, unpublished**. [§30.10](../spec/30-sdks-codegen.md) and M9's scope in [§31](../spec/31-milestones.md) say so: four SDK runtimes are published (Rust, Java, TypeScript, Python), and three container-based test kits (Java, TypeScript, Python). A Rust user tests against a container with the SDK as it is, or against the image.

## Consequences

The count in the spec is true. A Rust user has no embedded node in a crate; the cost is the dependency of every crate the node needs.

## Alternatives considered

- **Publish every crate.** About thirty crates become public API to maintain, to serve one test helper.
- **A container-based Rust test kit.** A fourth kit to maintain; it can be added later by a decision.
