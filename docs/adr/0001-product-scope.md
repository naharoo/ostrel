# 0001. Product scope

- Status: Accepted. Crate list in L126 extended by [0023](0023-clean-architecture-crate-dependency-rule.md); licensing decided in [0027](0027-licensing-and-dependency-policy.md). L4 amended by [1300](1300-the-roadmap-continues-past-m11-with-m12-the-postgres-backend.md)
- Date: 2026-12-03

## Context

Ostrel needs a fixed boundary before any design work: what kind of product it is, which languages it serves, which Backends ship first and how the code is packaged. These items come from the product owner's design interview (former decisions ledger, section "Product & scope") and keep their ledger numbers.

## Decision

- **L1.** Name: **Ostrel**. A Rust application acting as an RPC gateway/router: clients (callers and responders) hold durable connections to Ostrel; callers invoke registered operations without knowing who serves them.
- **L2.** SDKs: Rust, Java, TypeScript (Node, server-only — no browsers for gRPC), Python.
- **L3.** Topics / pub-sub are OUT of scope ("this is an RPC lib").
- **L4.** Backends in scope now: **in-memory** and **Redis** only. NATS out of scope for now (design must allow future backends incl. Postgres and NATS).
- **L5.** No Helm chart in this version.
- **L6.** Codebase: Cargo monorepo (workspace) with many crates; output is ONE binary run with different subcommands for different modes.

## Consequences

- Ostrel is RPC only; users who need pub-sub must use another system alongside it.
- Only two Backends ship, but the Backend abstraction must stay general enough for Postgres and NATS later.
- Four SDKs multiply the protocol and codegen surface that must stay compatible (see [0014](0014-sdk-design.md)).
- Without a Helm chart, users write their own Kubernetes manifests from the documented examples.
- One binary simplifies distribution; all modes share one build and one version.
