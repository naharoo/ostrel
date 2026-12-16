# 0565. The DEK lifecycle takes the `Clock` of the Backend crate, a narrow DEK store and an audit hook, and the port re-exports the types of its own signature

- Status: Accepted
- Date: 2026-12-16

## Context

`ostrel-crypto` may depend on `ostrel-config` and `ostrel-backend` and on nothing else of the workspace (`docs/architecture/dependency-rules.toml`), and the dependency rules are not changed by this work. Three things follow. The lifecycle reads time: `ostrel-crypto` may use the `Clock` of `ostrel-backend`, so no second clock and no `WarmupClock`-style seam is needed. It stores wrapped DEKs in the Backend (`put_dek`, `dek`), whose trait has some sixty methods, and `ostrel-crypto` may not dev-depend on an adapter, so a test would need a hand-written double of all of them. It must report each DEK it creates for the audit log, which `ostrel-core` owns and which depends on `ostrel-crypto`, not the other way round. Finally `DekId`, `Ts` and `KeyProviderKind`, which the `put_dek` and `dek` signatures and `WrappedDek` use, live in `ostrel-proto`, which `ostrel-crypto` may not depend on.

## Decision

`DekManager` takes an `Arc<dyn Clock>` (the node's Backend-time clock, the `Clock` port), an `Arc<dyn DekStore>`, an `Arc<dyn KeyProvider>` and a `DekCreatedSink`. `DekStore` is the two Backend methods the lifecycle uses, and `BackendDeks` makes any Backend one; it is a seam beyond the three ports of the architecture rules and is justified only by the two reasons above, so a reviewer may prefer a double of the whole Backend, which the dependency rules would let `ostrel-crypto` hold only by hand. `DekCreatedSink` is a closure the composition root fills with the audit entry `AuditEntry::dek_created`. `ostrel-backend::types` re-exports `DekId`, `Ts` and `KeyProviderKind` so the types of the port's signature are reachable through the port.

## Consequences

The lifecycle is tested without a Backend double of sixty methods, with gates on the store and the manual clock. The composition root wires `BackendDeks`, the node's clock and the audit sink in the stage that seals payloads. If the seam beyond the three ports is not wanted, replacing `DekStore` by `Backend` changes one trait and the test double.
