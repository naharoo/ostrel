# 0015. Deployment and binary

- Status: Accepted. Crate list in L126 extended by [0023](0023-clean-architecture-crate-dependency-rule.md) (adds ostrel-config, ostrel-e2e and xtask, plus the spec-default crates ostrel-crypto and ostrel-testkit); workspace build rules in [0026](0026-workspace-build-and-toolchain.md)
- Date: 2026-12-03

## Context

Ostrel ships as one binary deployed to Kubernetes. This decision fixes the deployment shape, where housekeeping runs, how migrations and local development work, the subcommand set and the workspace crate list. These items come from the former ledger section "Deployment & binary".

## Decision

- **L120.** One Deployment; control plane on a separate port of the same deployment, exposed separately & internally. No role split needed.
- **L121.** No CronJobs: housekeeping runs inside every node with atomic claims via backend.
- **L122.** `ostrel migrate` as k8s Job (Redis: key layout version markers; reserved for Postgres).
- **L123.** `ostrel dev`: single process, in-memory backend, permissive auth; `serve` with in-memory backend logs warning.
- **L124.** Subcommands: `serve`, `migrate`, `dev`, `config check`, `ctl …`, `contract check|push`, `keygen`, `secret hash`; busybox-style codegen when invoked as `protoc-gen-ostrel`.
- **L125.** Redis not deployed by Ostrel.
- **L126.** Workspace crates (proposed & accepted): ostrel (binary), ostrel-core, ostrel-backend (trait + conformance), ostrel-backend-redis, ostrel-backend-memory, ostrel-registry, ostrel-auth, ostrel-edge-grpc, ostrel-edge-http, ostrel-control (admin API, UI askama+htmx, MCP), ostrel-proto, ostrel-codegen, ostrel-sdk (Rust); `sdks/java`, `sdks/ts`, `sdks/python`.

## Consequences

- Operators manage a single Deployment and a separately exposed Control plane port; there are no special roles or leader pods.
- Housekeeping correctness depends on atomic Backend claims, so every Node does a share of reaping and sweeping.
- Users provide and operate Redis themselves.
- The protoc plugin ships inside the main binary, so codegen and gateway versions always match.
