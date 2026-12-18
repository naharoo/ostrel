# 0568. An op that encrypts its payloads is invalid where the cluster has no key provider

- Status: Accepted
- Date: 2026-12-16

## Context

An op whose effective `encrypt_payloads` is true asks for its payloads to be encrypted at rest. On a cluster whose
`crypto.payload_encryption.provider` is `none` there is no key to do it with. Until now the core refused such an
op as not supported yet, a refusal that existed only because nothing sealed a payload.

## Decision

- The registry has a new semantic rule, `ENCRYPTION_WITHOUT_PROVIDER`, an error: an op whose effective
  `encrypt_payloads` is true while the cluster has no provider breaks it, whatever layer set the value. A push
  that carries the op is rejected, and an op already registered is marked INVALID, so a call of it ends
  `REJECTED/POLICY_INVALID` and a Responder cannot register it.
- The refusal of `encrypt_payloads: true` as not supported is lifted: the core no longer has a list of call
  semantics it does not support, and `Rejection::NotYetSupported` and `RegisterRefused::NotYetSupported` go.
- The rule reads the cluster's provider through the flag the rules already take for the forward-token warning.

## Consequences

An op is never stored in the clear against its contract. An op with `encrypt_payloads: true` and a provider is
admissible, which is why admission seals and every reader opens in the same change.
