# 0002. Ubiquitous language

- Status: Accepted. The canonical glossary now lives in `docs/GLOSSARY.md` ([0020](0020-documentation-layout.md))
- Date: 2026-12-03

## Context

The design interview fixed the names used for Ostrel's concepts so that the spec, code, SDKs, UI and documentation say the same thing. Several common alternatives (broker, provider, scatter) were explicitly rejected. These items come from the former ledger section "Ubiquitous language (accepted)".

## Decision

- **L7.** Ostrel / Node / Cluster; **Backend** is ONE concept (no Broker/Store split); adapters declare capabilities. Listener / Edge; Registry.
- **L8.** Client; **Caller**; **Responder** (NOT provider/server/callee); Handler; Principal.
- **L9.** Contract; Service; Operation (op); **Exchange Pattern** with values **request-response, request-stream, stream-request, channel** (RSocket style); Op Policy.
- **L10.** Group; Registration; Lease; heartbeats; Dispatch = **Unicast | Broadcast** (not "scatter"); Collect Policy.
- **L11.** Call (call_id, Deadline); Invocation; Attempt; Retry (policy-driven) vs Redelivery (lease lost, at-least-once); Outcome; Attach/Re-attach; Idempotency Key, Dedup Scope, Dedup Window, Dedup Record.
- **L12.** Auth surfaces named **Client auth**, **User auth** (on-behalf-of), **Control auth**. Admin API + UI + CLI + MCP collectively = **Control plane**; calls = data plane.

## Consequences

- Type, module, metric and config names follow these terms; reviewers reject synonyms such as provider, worker, broker, store or scatter.
- A single Backend concept means one trait carries both state and brokering, so capability flags rather than separate traits express adapter differences.
- Retry and Redelivery are distinct words with distinct rules; mixing them up in code or docs is a defect.
