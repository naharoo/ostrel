# 0024. SOLID and DRY

- Status: Accepted
- Date: 2026-12-03

## Context

Design principles written for object-oriented languages are often applied to Rust literally, which produces interface-for-everything code and premature abstractions. Ostrel needs a shared reading of SOLID and DRY that fits Rust and the crate layout of [0023](0023-clean-architecture-crate-dependency-rule.md), plus an explicit review bar.

## Decision

**SOLID, read idiomatically for Rust.**

- **SRP**: one reason to change per module and per crate.
- **OCP**: new Backends, key providers and Listeners plug in through ports without touching core.
- **LSP**: every Backend adapter must pass the conformance suite, which is the executable substitutability contract.
- **ISP**: internal traits stay narrow. The `Backend` trait is deliberately broad because the spec makes each method one atomic state transition.
- **DIP**: core depends on ports only.

No speculative abstraction, no Java-style interface for everything, no traits with only one implementation.

**DRY is about knowledge, not text.** Every rule, constant, mapping and algorithm has exactly one authoritative home in production code, for example the mapping from outcome to dedup-record effect, the retry-safety rule, and descriptor canonicalisation. Look-alike code is extracted only after the Rule of Three. Tests may repeat setup for readability.

**Review bar.** Code is written as if Robert C. Martin and Martin Fowler review it with full strictness: small functions, intention-revealing names, no flag arguments, no primitive obsession (use newtypes), command–query separation, no hidden side effects, errors as typed values.

## Consequences

- A rule change touches one place, so behaviour cannot diverge between copies.
- Some duplication is tolerated until a third occurrence proves the abstraction.
- Reviews will reject code that works but has long functions, boolean parameters or bare primitives for domain values, which slows initial delivery in exchange for maintainability.
- New traits need justification, which keeps indirection low.
