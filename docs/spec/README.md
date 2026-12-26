# Ostrel — Technical Specification

**Version:** 1.0 (implementation baseline)
**Status:** Approved design, ready for implementation
**Audience:** engineers and LLM coding agents implementing Ostrel

Read [§0](00-how-to-read.md) first. Product decisions behind this spec are in [`docs/adr/`](../adr/README.md); the ubiquitous language is [`docs/GLOSSARY.md`](../GLOSSARY.md).

| § | Section |
|---|---|
| 0 | [How to read this document](00-how-to-read.md) |
| 1 | [Product overview](01-product-overview.md) |
| 2 | [Glossary (ubiquitous language)](02-glossary.md) |
| 3 | [Architecture](03-architecture.md) |
| 4 | [Repository, crates, build](04-repository-crates-build.md) |
| 5 | [Binary & subcommands](05-binary-subcommands.md) |
| 6 | [Deployment & runtime](06-deployment-runtime.md) |
| 7 | [Configuration system](07-configuration.md) |
| 8 | [Contracts & IDL](08-contracts-idl.md) |
| 9 | [Registry](09-registry.md) |
| 10 | [Op Policy — full field reference](10-op-policy.md) |
| 11 | [Call model & lifecycle](11-call-lifecycle.md) |
| 12 | [Outcomes](12-outcomes.md) |
| 13 | [Retries & redelivery](13-retries-redelivery.md) |
| 14 | [Idempotency & deduplication](14-idempotency-dedup.md) |
| 15 | [Broadcast](15-broadcast.md) |
| 16 | [Streaming](16-streaming.md) |
| 17 | [Cancellation, detach, attach](17-cancellation-detach-attach.md) |
| 18 | [Responders: sessions, registrations, leases, capacity, progress](18-responders.md) |
| 19 | [Backend abstraction](19-backend-abstraction.md) |
| 20 | [In-memory backend (`ostrel-backend-memory`)](20-backend-memory.md) |
| 21 | [Redis backend (`ostrel-backend-redis`)](21-backend-redis.md) |
| 21a | [Postgres backend (`ostrel-backend-postgres`)](21a-backend-postgres.md) |
| 22 | [Clustering, reapers, notifications, failure handling](22-clustering-reapers.md) |
| 23 | [Edge: gRPC gateway protocol](23-edge-grpc.md) |
| 24 | [Edge: HTTP + SSE API](24-edge-http.md) |
| 25 | [Authentication & authorization](25-auth.md) |
| 26 | [Quotas & capacity](26-quotas-capacity.md) |
| 27 | [Payload handling & encryption at rest](27-payload-encryption.md) |
| 28 | [Observability](28-observability.md) |
| 29 | [Control plane](29-control-plane.md) |
| 30 | [SDKs & codegen](30-sdks-codegen.md) |
| 31 | [Milestones & acceptance criteria](31-milestones.md) |
| 32 | [Security considerations](32-security.md) |
| 33 | [Index of spec defaults and open items](33-defaults-and-decisions.md) |
| App. A | [Protobuf files](a-protobuf-files.md) |
| App. B | [Example cluster config](b-example-config.md) |
| App. C | [Kubernetes examples (illustrative)](c-kubernetes-examples.md) |
| App. D | [Redis key schema](d-redis-key-schema.md) |
| App. E | [State machines](e-state-machines.md) |
| App. F | [Backend conformance test catalogue](f-conformance-catalogue.md) |
| App. G | [Postgres schema](g-postgres-schema.md) |

Finding a subsection: headings carry their § number, e.g. `grep -rn "^#.* 13.5 " docs/spec`.
