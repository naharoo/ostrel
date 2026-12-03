# 0018. Payloads at rest

- Status: Accepted
- Date: 2026-12-03

## Context

Request and response payloads pass through and are stored in the Backend, which may be shared infrastructure. This decision covers optional encryption at rest, payload size limits, retention, who may view payloads in the Control plane, and keeping payloads out of logs and traces. These items come from the former ledger section "Payloads at rest".

## Decision

- **L131.** Optional payload encryption at rest, global + per op, AES-256-GCM applied by core before backend; metadata Ostrel must read stays plaintext; key provider pluggable: `static` (env/file keys, active + decrypt_only rotation) and `aws-kms` (envelope encryption: GenerateDataKey, wrapped DEKs stored in backend by dek_id, payload header {dek_id, nonce}, DEK cache, rotation by time and count, AAD includes call_id + op, KMS encryption context op + tenant, EKS Pod Identity/IRSA, optional per-tenant master keys for crypto-shredding, wrapped DEKs retained until longest payload retention). Later: GCP KMS, Azure Key Vault, Vault Transit.
- **L132.** Encryption default off; startup warning if backend connection not TLS.
- **L133.** `max_request_bytes`/`max_response_bytes` in Op Policy, global default 1 MB; larger → REJECTED at edge; no large-blob offload.
- **L134.** Minimize retention: payloads deleted ASAP; call records may be retained longer than payloads.
- **L135.** Payload visibility in Control plane: admin only + per-op `inspectable: true`; payload views audit-logged.
- **L136.** Logs and traces never include payloads by default; per-op opt-in debug payload logging, off by default.

## Consequences

- Encryption happens in core, so Backend adapters only ever see ciphertext and never need key access.
- Metadata needed for routing, dedup and expiry stays readable in the Backend even when payloads are encrypted.
- The `KeyProvider` port allows further KMS integrations without touching core.
- Large payloads must be handled by applications (for example by passing references); Ostrel rejects them.
- Per-tenant master keys allow crypto-shredding but add KMS cost and DEK management complexity.
