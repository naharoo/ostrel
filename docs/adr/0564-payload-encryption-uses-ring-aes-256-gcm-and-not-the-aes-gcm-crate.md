# 0564. Payload encryption uses `ring`'s AES-256-GCM and not the `aes-gcm` crate

- Status: Accepted
- Date: 2026-12-16

## Context

[§4.2](../spec/04-repository-crates-build.md) names `aes-gcm` for AEAD and allows another with an ADR. The workspace already depends on `ring` (JWT signing, the system random generator, keygen, TLS via `rustls`), which provides AES-256-GCM with a nonce type that cannot be built from anything but a unique 96-bit value and an API that appends the tag.

## Decision

`ostrel-crypto` seals and opens with `ring::aead` (`AES_256_GCM`, `LessSafeKey`) and draws nonces from `ring::rand::SystemRandom`. The envelope and the wrapping of a DEK by the static provider use the same primitive. `zeroize` is added to `[workspace.dependencies]` to clear plain DEKs and master keys when they are dropped.

## Consequences

No second cryptography stack is added and the dependency review covers one crate fewer. The binary format and associated data are the spec's, so the choice of crate is invisible outside `ostrel-crypto`.
