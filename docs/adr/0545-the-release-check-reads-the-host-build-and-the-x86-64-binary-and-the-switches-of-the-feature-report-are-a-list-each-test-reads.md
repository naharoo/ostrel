# 0545. The release check reads the host build and the x86_64 binary, and the switches of the feature report are a list each test reads

- Status: Accepted. Amends [0531](0531-the-binary-reports-the-features-it-was-built-with-and-the-release-check-reads-them-from-the-binary.md)
- Date: 2026-12-16

## Context

`just release-check` reads the glibc build of the host and `just dist` runs only the binary of the machine's architecture, so the aarch64 binary that ships is not executed in CI. The `test_clock` value was an `||` of two constants, and dropping the Redis Backend's from it changed no test result, because every test build has the core's on.

## Decision

The check is sound for as long as no target-specific dependency enables `test-clock` or `profiling`: the features are the same on every target, since nothing switches one on per target. A dependency that did would have to be checked on the binary of its target first. `BuildFeatures::compiled` takes the switches from `TEST_CLOCK_SWITCHES`, one entry per crate that owns one, and `from_switches` folds them; a test pins the list to the two constants and another pins the fold on each combination, both seen to fail when the Redis entry is dropped or the fold is changed.

## Consequences

A new crate with its own `test-clock` is added to the list or the report is silent about it.
