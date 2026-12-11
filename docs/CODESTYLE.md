# Code style

The bar: write every change as if Robert C. Martin and Martin Fowler will review it with full strictness. Mechanical rules (formatting, lints, the dependency rule, licences) are enforced by tooling (`just ready`); this document covers what tooling cannot check. Decisions: [ADR 0023](adr/0023-clean-architecture-crate-dependency-rule.md), [ADR 0024](adr/0024-solid-and-dry.md), [ADR 0025](adr/0025-comment-policy.md).

## Architecture

- Respect the dependency rule ([`ARCHITECTURE.md`](ARCHITECTURE.md)). Business rules live in domain crates; adapters translate and nothing else. If an edge handler or a Redis script starts deciding something, the decision belongs in core.
- Ports are `Backend`, `Clock` and `KeyProvider`, and they are the only traits that abstract over an implementation, apart from the narrow time seam of a crate that may not depend on `ostrel-backend` (`WarmupClock`, `Waits`), which the composition root fills from `Clock`. Never add one "for flexibility" or as a test seam: code whose I/O a test must replace takes plain functions or values as parameters, at most grouped in a small struct of function fields (as `SecretSource` is).

## SOLID, read for Rust

- **Single responsibility**: one reason to change per module, type and function. A module named after a glossary concept owns that concept's rules.
- **Open/closed**: new Backends, key providers and listeners plug in through ports without touching core.
- **Liskov substitution**: every Backend adapter passes the conformance suite. Substitutability is proven by tests, not assumed.
- **Interface segregation**: internal traits stay narrow. The `Backend` trait is deliberately broad because each method is one atomic state transition defined by the spec.
- **Dependency inversion**: core depends on ports, never on adapters or frameworks.

## DRY is about knowledge

- Every rule, constant, mapping and algorithm has exactly one authoritative home: the outcome → dedup-record effect, the retry safety rule, descriptor canonicalisation, the HTTP status mapping. If two places must agree, one of them derives from the other.
- Look-alike code is not duplicated knowledge. Extract an abstraction only on the third occurrence (Rule of Three) and only when the occurrences change for the same reason.
- Tests may repeat setup for readability (see [`TESTING.md`](TESTING.md)).

## Clean code

- **Names** come from [`GLOSSARY.md`](GLOSSARY.md). A name says what a thing is or does in the domain, not how it is implemented (`DedupRecord`, not `RedisHashWrapper`). No banned synonyms, no abbreviations beyond the glossary's (`op`, `reg_id`), no `data`, `info`, `manager`, `helper`, `util`, `handle_stuff`.
- **Functions** are small and do one thing at one level of abstraction. No boolean flag parameters: use an enum or two functions. Command–query separation: a function either changes state or answers a question.
- **Types over primitives**: newtypes for identifiers, durations, sizes and keys; enums for closed sets (exhaustive `match`, no wildcard arm over a domain enum); parse, don't validate (validating constructors, then trust the type).
- **No hidden side effects**: a function's signature and name reveal what it touches. Global mutable state is not used.
- **Errors are values**: library crates return typed errors (one error enum per operation or module, `thiserror`), preserving the source chain; `anyhow` is acceptable only in the binary and `xtask`. No `unwrap`/`expect`/`panic!` in production paths except where an invariant makes failure impossible, stated in the `expect` message. Map errors at boundaries (backend → outcome, outcome → HTTP status) in one place each.
- **Fail loudly**: an illegal argument, an unknown enum value, an unsupported case returns an error or is rejected. Never silently clamp, default or ignore unless the spec says so.
- **Async**: never block the runtime; never hold a lock across `.await`; every spawned task has an owner that awaits or cancels it.
- **Observability**: log with `tracing`, never `println!`; log fields follow spec [§28.2](spec/28-observability.md); never log payloads or tokens.
- **Dependencies**: add an external crate only when the work needs it, in `[workspace.dependencies]`, within the licence policy and the crates the dependency rule allows. Read the locked version's API before using it.

## Comments

A comment is allowed only when it states something the code itself cannot express:

- a non-obvious invariant or constraint;
- a deliberately surprising decision and why it was made;
- a workaround and its reason.

Before writing one, try to make it unnecessary: rename, extract a well-named function, introduce a type.

Explain hidden behaviour **once, at its definition site**. Callers never re-explain what a callee does; if a call site seems to need a comment about the callee, fix the callee's name or its doc instead.

Never write:

- comments that restate the code (`// increment the attempt`, `// call the backend`);
- comments that narrate the change or the reasoning to a reviewer (`// now uses the new API`, `// fixed the race`);
- section markers that state the obvious (`// imports`, `// helpers`);
- **ephemeral references**: spec section numbers (`§13.5`), bullet or list positions, ADR, milestone or work-package numbers, line numbers, issue-tracker states, or anything that breaks when a document is reorganised.

When code must point to the spec, use the spec's **stable names**: outcome codes (`RESPONDER_LOST`), detail codes (`ATTEMPT_TIMEOUT`), registry rule codes (`ALO_REQUIRES_UNARY`, `FIELD_DELETED`), config keys (`housekeeping.stop_grace`) and glossary terms. Conformance catalogue codes (`f28_…`) are immutable identifiers and are allowed in conformance test names.

The same rules apply to rustdoc. Document a public item when its name and types do not tell the whole story (errors it returns and when, invariants the caller must uphold, units); do not write docs that repeat the signature.
