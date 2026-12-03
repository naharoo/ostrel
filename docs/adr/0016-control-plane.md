# 0016. Control plane

- Status: Accepted. No configuration editing from the UI in v1, see [0032](0032-restart-to-apply-configuration.md)
- Date: 2026-12-03

## Context

Operators and CI need to inspect and manage contracts, registrations, calls and configuration. This decision fixes how the Control plane is built (no separate frontend project) and what the UI covers. These items come from the former ledger section "Control plane".

## Decision

- **L127.** Built-in admin UI baked into the Rust binary (no external SPA); server-rendered (askama + htmx) calling its own API; CLI calls the API; MCP endpoint; all share OIDC Control auth.
- **L128.** UI scope: registry browse/diff/check; live registrations, groups, leases; in-flight calls inspect & cancel; dedup records; effective Op Policy with source layer of each value; cluster config read-only; nodes & health.

## Consequences

- No JavaScript build toolchain is needed; the UI ships and versions with the binary.
- The UI, CLI and MCP all go through the same admin API and Control auth, so there is one authorisation model for every operator surface.
- Server-rendered pages limit how interactive the UI can be.
- Showing the source layer of each effective policy value requires the Registry to keep provenance during the layer merge.
