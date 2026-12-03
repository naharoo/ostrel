# 0023. Clean Architecture crate dependency rule

- Status: Accepted. Test seams amended by [0056](0056-config-value-types-after-the-config-audit.md)
- Date: 2026-12-03

## Context

The workspace has many crates (L126 in [0015](0015-deployment-and-binary.md)), and without an enforced rule dependencies drift until business logic depends on transports and storage. The original spec crate list also had two gaps: no crate owned configuration, and "policy resolution" sat in `ostrel-core` although the Registry must resolve the effective Op Policy at push time. Keeping it in core would make core and registry depend on each other. This decision maps Clean Architecture's dependency rule onto crates and makes it machine-checked.

## Decision

The workspace follows Clean Architecture's dependency rule, mapped to crates. The allowed edges are machine-readable in `docs/architecture/dependency-rules.toml` and checked in CI by `cargo xtask arch` (run through `just arch`); a forbidden edge fails the build.

**Layers.**

- **Foundation**
  - `ostrel-proto`: wire and internal protos, generated types, and the single descriptor-canonicalisation and content-hash implementation shared by the Registry and codegen.
  - `ostrel-config`: config schema, YAML loading and structural validation. No CEL evaluation.
- **Ports**
  - `ostrel-backend`: the `Backend` trait, its types, `Capabilities`, the `Clock` trait with `SystemClock` and `ManualClock`, and the conformance suite.
- **Domain and use cases**
  - `ostrel-auth`: CEL environments, JWT/JWKS, attribute mapping, authorization server logic.
  - `ostrel-crypto`: payload envelope, `KeyProvider` port, the static provider, and the aws-kms provider behind a cargo feature.
  - `ostrel-registry`: contract storage logic, descriptor pools, option parsing, Op Policy layer merge and caps validation, semantic and breaking-change rules.
  - `ostrel-core`: call lifecycle, caller tightening and policy snapshot, outcomes, retries, dedup, broadcast and collect, streams, reapers, cancellation, attachments.
- **Driven adapters**: `ostrel-backend-memory`, `ostrel-backend-redis`.
- **Driving adapters**: `ostrel-edge-grpc`, `ostrel-edge-http`, `ostrel-control`. They translate between transport and core use cases and hold no business rules. They do not depend on `ostrel-backend` or any Backend adapter; core re-exports the types they need.
- **Composition root**: the `ostrel` binary crate is the only place that knows concrete adapters.
- **Clients**: `ostrel-sdk` depends only on `ostrel-proto`; `ostrel-codegen` depends only on `ostrel-proto`.
- **Test-only**: `ostrel-testkit`, `ostrel-e2e`.
- **Tooling**: `xtask`.

**I/O frameworks.** Domain crates must not depend directly on I/O frameworks (tonic, axum, hyper, tower, redis/fred, aws-*, askama, rmcp). Exceptions are listed explicitly in the rules file, for example `ostrel-auth` may use an HTTP client for JWKS, and `ostrel-crypto`'s `aws-kms` feature may use the AWS SDK.

**Abstraction seams.** The only sanctioned dependency-inversion ports are `Backend`, `KeyProvider` and `Clock`. A new trait needs a second real implementation or a genuine test need.

This decision adds `ostrel-config`, `ostrel-e2e` and `xtask` to the L126 crate list, keeps the spec-default crates `ostrel-crypto` and `ostrel-testkit`, and moves the Op Policy layer merge and caps validation from core into `ostrel-registry`.

## Consequences

- Architecture violations fail CI instead of being caught (or missed) in review.
- Registry, auth and edges can read configuration without depending on core.
- There is no core↔registry cycle: core consumes the resolved policy the Registry produces.
- Edges must go through core for everything, so core's public API has to expose the types edges need.
- Changing the rules file is an architecture change and needs review like any ADR-level decision.

## Alternatives considered

- **Config types inside `ostrel-core`.** Rejected: registry, auth and edges all need config, so they would all depend on core.
