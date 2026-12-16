# 0531. The binary reports the features it was built with and the release check reads them from the binary

- Status: Accepted. Amended by [0545](0545-the-release-check-reads-the-host-build-and-the-x86-64-binary-and-the-switches-of-the-feature-report-are-a-list-each-test-reads.md)
- Date: 2026-12-15

## Context

`ostrel-e2e` and `ostrel-bench` turn `test-clock` on in their normal dependencies, so any build that names `--workspace` unifies it into the `ostrel` binary. `profiling` is a feature of `ostrel` itself. A shipped binary must have both off, and a check that reads `Cargo.toml` or `cargo tree` can say one thing while the artefact is another.

## Decision

`ostrel version` reports `"features": {"test_clock": bool, "profiling": bool}`. Each value is a `cfg!` evaluated in the crate whose code the feature changes (`ostrel_core::node_clock::COMPILED_WITH_TEST_CLOCK`, the same constant in `ostrel-backend-redis`, and `ostrel`'s own `profiling`), so the report is of what was compiled into this binary and not of what the build was asked for. `test_clock` is on if either crate has it on.

`just release-check` builds `-p ostrel --release --locked`, runs the binary's `version` and fails unless both values are `false`. It takes the cargo arguments as its argument, so `just release-check --workspace` is the build it must refuse, and does.

## Consequences

The check asks the artefact itself and cannot rot with the feature graph. A new test-only feature is not covered until it is added to the report. The report gains a field, which the existing readers ignore.
