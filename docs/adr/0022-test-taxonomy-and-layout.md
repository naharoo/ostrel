# 0022. Test taxonomy and layout

- Status: Accepted
- Date: 2026-12-03

## Context

[0021](0021-test-driven-development.md) makes tests mandatory; this decision says where each kind of test lives and how tests run. Inline `mod tests` blocks bloat source files that agents must read, and the spec's original root `tests/` directory does not work in a Cargo workspace without a root package.

## Decision

**Unit tests** live in a sibling file next to the source. For `src/foo.rs` the tests are in `src/foo_test.rs`, included at the bottom of `foo.rs` with:

```rust
#[cfg(test)]
#[path = "foo_test.rs"]
mod foo_test;
```

The test module is a child module, so it has private access, and it is compiled out of non-test builds. For a module directory `src/foo/mod.rs`, the tests are in `src/foo/mod_test.rs`, included the same way.

**Integration tests** exercise the public API of one crate and live in `crates/<crate>/tests/`. They may use a testcontainers Redis.

**Backend conformance** is a library in `ostrel-backend`, as the spec mandates. Each adapter crate runs it from its own `tests/`.

**End-to-end, multi-node, chaos and milestone-acceptance tests** live in the non-published crate `crates/ostrel-e2e`, which replaces the spec's original root `tests/` directory.

**Benchmarks** live in `benches/` of the relevant crate (criterion or divan) and are not part of the CI gates.

**Runner.** cargo-nextest with retries disabled: a flaky test is a bug to fix, not to retry.

**Redis-dependent tests** use testcontainers with a Redis or Valkey container.

**Shared fixtures.** Builders and fixtures shared across crates live in `ostrel-testkit`. A crate may dev-depend on `ostrel-testkit` only if `ostrel-testkit` does not depend on that crate; this avoids duplicate-crate type mismatches.

**Test style.** Tests may duplicate setup for readability. No assertion-hiding test frameworks. A test reads top to bottom.

## Consequences

- Source files stay short, and agents can read code and its tests separately.
- Unit tests keep private access without making items `pub(crate)` for testing.
- Integration and e2e tests need Docker for testcontainers.
- Crates that `ostrel-testkit` depends on cannot use it in their own tests and must build their fixtures locally.
- Disabling retries makes flaky tests visible immediately; they block the gate until fixed.
