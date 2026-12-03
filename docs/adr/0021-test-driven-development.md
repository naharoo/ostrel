# 0021. Test-driven development

- Status: Accepted
- Date: 2026-12-03

## Context

Ostrel is built mostly by coding agents, and its correctness depends on subtle state transitions (outcomes, dedup, leases, credits). Code written before its tests tends to get tests shaped around the implementation, and agents under pressure tend to weaken tests until they pass. The project needs a mandatory, checkable test-first discipline and a clear rule for what tests must cover.

## Decision

**The loop.** All library code is written test-first:

1. Write the test or tests.
2. Run them and observe them fail. A compile error counts as red.
3. Write the code.
4. Run again and iterate on the code under test until green.
5. Observe green.

Never edit, weaken, skip or delete a test to make it pass; fix the subject under test. There is no ceremony of committing after each red or green step; commits stay reasonably sized. As evidence, the PR description summarises the observed red output.

**Scope.**

- Mandatory for library crates: core, backend and its conformance suite, registry, config, auth, crypto, edge protocol logic, SDK runtime, codegen and xtask.
- For wiring (composition in `main.rs`), askama templates and UI, and generated code, tests are still required but may be written at integration level after a spike.
- For Backend adapters the conformance suite is the test-first artifact: write the conformance tests for a Backend method before implementing that method.

**Coverage of behaviour.** Tests cover everything, not only happy paths. Every illegal argument, violated precondition and unsupported case gets a test asserting that it fails loudly, with a typed error or a documented panic. Silent clamping or defaulting is never acceptable.

**Parse, don't validate.** Domain newtypes (OpId, CallId, group names, durations, keys, …) have validating constructors so illegal states are unrepresentable and the test surface concentrates on those constructors.

**Property-based tests** (proptest) for algorithmic hotspots: descriptor canonicalisation and hashing, GCRA, backoff and jitter math, the breaking-change checker, sequence and credit accounting, and scope expressions.

**Coverage measurement.** Coverage is measured with cargo-llvm-cov for information only. There is no target and no gate, because a numeric target becomes an end in itself.

## Consequences

- Every behaviour in a library crate has a test that was seen failing first, which proves the test can detect the defect.
- Reviewers can check the red evidence in the PR description.
- Error paths get as much test attention as happy paths, which makes the test suite large.
- Newtypes add some boilerplate but remove whole classes of invalid input from the rest of the code.
- Without a coverage gate, reviewers must judge test completeness themselves.
