# 0746. The envelope and the static key provider seal with aes-gcm of RustCrypto, which clears its round keys

- Status: Accepted. Amends [0578](0578-a-scope-makes-its-dek-and-a-dek-is-opened-under-a-lock-of-their-own-idle-deks-are-dropped-and-a-credential-error-of-kms-is-asked-again.md)
- Date: 2026-12-18

## Context

The envelope and the static key provider built a `ring` `LessSafeKey` for every seal, open, wrap and unwrap. `ring` expands the key into a schedule of its own and clears nothing when it is dropped, and the copy cannot be reached from outside `ring`: the round keys of a DEK stayed in freed memory of a node until overwritten, the one copy of a key [ADR 0578](0578-a-scope-makes-its-dek-and-a-dek-is-opened-under-a-lock-of-their-own-idle-deks-are-dropped-and-a-credential-error-of-kms-is-asked-again.md) left.

## Decision

`aead::Cipher` of `ostrel-crypto` is the one place AES-256-GCM is built and run, and it is `aes-gcm` 0.11 of RustCrypto with its `zeroize` feature: the round keys of `aes` and the hash key of `ghash` are cleared when the cipher drops (`aead.rs` holds a compile-time bound that `Aes256Gcm` is `ZeroizeOnDrop`, which `aes-gcm` implements only with its `zeroize` feature, so that removing the feature stops the crate compiling; `Cipher` makes no such claim itself, and a test of the crate states the same bound on the library's own type). The envelope's bytes are as before: `version | provider | dek_id_len | dek_id | nonce | ciphertext || tag`, a 12-byte nonce drawn from `ring`'s `SystemRandom`, the same associated data. `ring` stays in the crate for the nonce and for the DEK's random bytes, and the tests keep it as the independent reference: `aead_test` seals and opens the same bytes with both at nine lengths across the block and counter boundaries under associated data of none, one block and two, and the envelope and static provider tests open with `ring` what the crate sealed.

The dependency is `aes-gcm` with `default-features = false` and `aes`, `alloc` and `zeroize`, which brings `aead`, `aes`, `cipher`, `ctr`, `ghash`, `polyval`, `universal-hash`, `inout`, `cpubits` (all MIT or Apache-2.0, accepted by `deny.toml`; `cargo deny` reports bans, licences, sources and advisories ok).

Measured on aarch64 with the hardware AES and PMULL paths, release profile, one cipher built per operation as the node does, `seal` of one payload: 64 B 0.23 us with `ring` and 0.35 us with `aes-gcm`; 1 KiB 0.46 and 0.64; 16 KiB 3.85 and 5.51; 1 MiB 191 and 350 (2.2 to 5.5 GB/s against 1.6 to 3.0). A call costs about 490 us of node CPU, so the 0.2 us of a 1 KiB payload is 0.04 % of it and the 160 us of a payload at the largest size is a third; no payload is on the node's hot path unless encryption is on. x86_64 is not measured: no machine here is one.

## Consequences

The round keys of a DEK and of a master key no longer outlive their cipher. Payload encryption costs 1.4 to 1.8 times as much CPU as `ring` did for the same bytes. The cookie-sealing key of the control port's UI sessions (`ostrel-auth`) still builds a `ring` key: it lives as long as the process by design and is no DEK in freed memory, so it is not what the row named.

## Alternatives considered

Keeping `ring` and accepting the limitation: `ring` offers no clearing and the cost of leaving a DEK's round keys in freed memory is a security one, while the cost of the switch is the measured CPU above. Another AEAD crate: `aes-gcm` is the RustCrypto implementation whose `zeroize` feature covers the round keys and the hash key, and its API reaches the same wire format.
