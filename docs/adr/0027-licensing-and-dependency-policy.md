# 0027. Licensing and dependency policy

- Status: Accepted. Amended by [0909](0909-each-sdk-language-has-its-own-quality-gate-and-just-ready-stays-the-rust-gate.md)
- Date: 2026-12-03

## Context

The spec left licensing as an open item. Ostrel's own license and the licenses of its dependencies must be compatible and checked automatically, and users need to know which Redis-compatible servers are supported given Redis's license changes.

## Decision

- Ostrel is licensed under Apache-2.0 (`LICENSE`).
- Dependencies must be permissively licensed. Allowed: MIT, Apache-2.0 (including `WITH LLVM-exception`), BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, Unicode-DFS-2016, CC0-1.0. The list is adjusted through an ADR when a real crate needs another permissive license.
- Copyleft licenses (GPL, AGPL, LGPL, SSPL) and unknown licenses are denied.
- cargo-deny enforces this in CI from day one, checking licenses, advisories, bans and sources (crates.io only).
- Redis server licensing does not affect client crates. Valkey is the recommended open-source server; both Redis OSS ≥ 7.0 and Valkey ≥ 7.2 are supported.

This resolves the former spec open item "licensing".

## Consequences

- Users can embed and redistribute Ostrel under permissive terms.
- Some crates are unavailable because of their license; alternatives must be found or an ADR written.
- Git dependencies and other registries are rejected by cargo-deny.
- The Redis adapter must be tested against both Redis and Valkey.
