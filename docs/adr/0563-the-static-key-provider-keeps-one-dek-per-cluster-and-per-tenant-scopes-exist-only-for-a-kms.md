# 0563. The static key provider keeps one DEK per cluster, and per-tenant DEK scopes exist only for a KMS

- Status: Accepted
- Date: 2026-12-16

## Context

[§27.3](../spec/27-payload-encryption.md) says a node creates a DEK per DEK scope and lets the `aws-kms` provider choose `cluster`, `tenant` or `tenant_op`. The `static` provider has no `dek_scope` key. Its master keys are one document held by the operator, so a tenant has no key of its own to destroy and nothing is gained by one DEK per tenant and op: it would only multiply DEKs, wrapped records and Backend writes.

## Decision

The `static` provider's DEK granularity is `cluster` (`StaticKeyProvider::GRANULARITY`): the composition root maps every tenant and op to the cluster scope with `DekScope::of`, so a node holds one DEK per rotation and the wrapped DEK names tenant `-` and op `*`. The provider records the scope it is given and decides nothing else about it. Per-tenant and per-op scopes belong to the `aws-kms` provider and its `dek_scope` key.

## Consequences

A cluster that wants crypto-shredding per tenant needs the KMS provider; the static provider cannot give it. One DEK serves all calls of a node until its age or its uses end, which `dek_rotation.max_uses` bounds well below the AES-GCM random-nonce limit.
