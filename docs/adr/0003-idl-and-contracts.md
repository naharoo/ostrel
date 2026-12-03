# 0003. IDL and contracts

- Status: Accepted. Extension numbers decided in [0030](0030-protobuf-extension-numbers.md)
- Date: 2026-12-03

## Context

Callers and Responders agree on operations through a Contract. Ostrel must define the IDL, how contracts are versioned, how they reach the Registry, how changes are validated, and how they are rolled out and rolled back without restarts. These items come from the former ledger section "IDL & contracts".

## Decision

- **L13.** IDL = **protobuf** (`service`/`rpc`/`stream` syntax) + Ostrel custom options; NOT gRPC codegen. Own codegen plugin generates service stubs only; standard protobuf message codegen per language is reused.
- **L14.** Major version in protobuf package (`acme.orders.v1`); OpId e.g. `acme.orders.v1.Orders/Create`; breaking change = new package, served side by side.
- **L15.** Within a major: only compatible changes; registry rejects breaking changes (buf-style rules, wire + JSON); each accepted change = new revision (number + content hash).
- **L16.** Mixed revisions interoperate; gateway validates against latest revision.
- **L17.** Policy changes apply to new calls only; each call snapshots its Op Policy at creation.
- **L18.** Contracts registered by **CI** via admin API with a dry-run `check`; responders send compiled descriptor hash on registration; incompatible responders rejected.
- **L19.** Ops can be deprecated (callers get warning header); removal only when nothing registered to serve it.
- **L20.** Unit of registration = one protobuf package pushed as FileDescriptorSet incl. dependencies; each contract revision has its own descriptor pool.
- **L21.** Contracts stored in the backend; nodes cache in memory; changes picked up live via notifications with polling fallback; no restart for contract changes.
- **L22.** Push authorization: package-prefix ownership mapped to owners in cluster config; CI authenticates via Control auth (e.g. GitHub/GitLab OIDC).
- **L23.** `contract check` runs all push checks: compile, option validation, CEL type-check, caps, breaking-change, servability.
- **L24.** Deploy order: push contract → deploy responders → deploy callers. Unknown fields: protobuf passes through; JSON rejects by default with per-op option to ignore.
- **L25.** Rollback = new revision; breaking rollback requires admin `--force`, audited. Keep last N revisions. Delete contract requires no live registrations and no in-flight calls.
- **L26.** Registration-time validation of IDL (caps not exceeded, idempotency field exists & scalar, AT_LEAST_ONCE only on unary, option consistency, backward compatibility, etc.).

## Consequences

- Users keep their existing protobuf toolchains for messages; Ostrel only owns the service-stub generator.
- The Registry must implement a breaking-change checker for both wire and JSON compatibility, and a single descriptor canonicalisation and content-hash algorithm shared with codegen.
- Contract changes are live, so every node must handle multiple concurrent revisions and per-call policy snapshots.
- Deployment order becomes an operational rule that CI pipelines must follow.
- Rollback is never a rewind; it is always a forward revision, which keeps history auditable but makes breaking rollbacks deliberately awkward.
