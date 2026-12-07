# 0019. Milestones

- Status: Accepted. Delivery workflow defined in [0040](0040-delivery-workflow.md). Amended by [0133](0133-the-roadmap-after-m2-rescoped.md)
- Date: 2026-12-03

## Context

The scope agreed in 0001–0018 is too large to build at once. This decision orders it into five milestones, each usable on its own, and lists the areas where the spec author may choose sensible defaults. These items come from the former ledger section "Milestones (accepted)"; the M1–M5 lines all belong to L137.

## Decision

- **L137.** Milestones:
  - M1 Core loop (Rust only): contracts/registry/options/revisions; in-memory + Redis backends + conformance suite; gRPC edge request-response unicast at-most-once; outcomes, deadlines, cancel, re-attach, reapers; client auth (federation + client_secret) + CEL authz; Rust SDK + codegen + `ostrel dev`.
  - M2 Reliability: at-least-once, redelivery, dedup, retries; broadcast + collect; quotas, capacity, group_max_in_flight, OVERLOADED; progress_interval.
  - M3 Streaming + other SDKs: four exchange patterns with credits; Java/TS/Python SDKs + codegen + test kits; capability negotiation hardened.
  - M4 External edge & users: HTTP+SSE, async calls, JSON transcoding; User auth attribute mappings, tenant resolution, visibility labels.
  - M5 Control plane & security: admin API, UI, CLI, MCP with Control auth; payload encryption (static then KMS); audit log; private_key_jwt.
- **L138.** Items to fill with sensible defaults (accepted): custom headers caller→responder via allow-listed prefix; audit log events; health/readiness probes; MCP tool set (read-only by default); config file layout; metric names; error-detail sanitization rules.

## Consequences

- Only the Rust SDK exists until M3; other SDK directories are created when M3 starts ([0026](0026-workspace-build-and-toolchain.md)).
- M1 is deliberately narrow (unary, unicast, at-most-once, gRPC only), so the Backend trait and core must already be shaped for features that arrive in M2–M5.
- Items under L138 are spec defaults: they can change through later ADRs without revisiting product-owner decisions.
