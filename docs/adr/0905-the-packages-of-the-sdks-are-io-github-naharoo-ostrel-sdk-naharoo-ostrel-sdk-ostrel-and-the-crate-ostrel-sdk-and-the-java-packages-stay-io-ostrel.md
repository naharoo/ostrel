# 0905. The packages of the SDKs are io.github.naharoo:ostrel-sdk, @naharoo/ostrel-sdk, ostrel and the crate ostrel-sdk, and the Java packages stay io.ostrel

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §30.1](../spec/30-sdks-codegen.md) and [§4.1](../spec/04-repository-crates-build.md) named the packages `io.ostrel:ostrel-sdk`, `@ostrel/sdk`, `@ostrel/testkit` and `ostrel` on PyPI. Maven Central grants a group `io.ostrel` only to whoever proves they own the domain `ostrel.io`, which the project does not; it grants `io.github.<account>` on proof of the GitHub account, which the maintainer has. npm names a scope after a user or an organisation, which the project does not hold as `ostrel`. On 2026-12-19 the maintainer chose the names below. The Java package of the generated option classes, `io.ostrel.options` (the `java_package` of `proto/ostrel/options.proto`), is a namespace of classes and needs no domain; the file is in the import closure of every contract, so changing its text changes its canonical descriptor and every content hash, the goldens and the fixtures' hashes with it, for no functional gain.

## Decision

- Maven: `io.github.naharoo:ostrel-sdk` and `io.github.naharoo:ostrel-testkit`.
- npm: `@naharoo/ostrel-sdk` and `@naharoo/ostrel-testkit`.
- PyPI: `ostrel` (the test kit is the `testkit` extra, [ADR 0915](0915-the-python-test-kit-is-the-testkit-extra-of-the-ostrel-package.md)); the import name is `ostrel`.
- crates.io: `ostrel-sdk` (and the crates of [ADR 0908](0908-rust-publishes-ostrel-proto-ostrel-sdk-and-ostrel-codegen-and-the-rust-test-kit-stays-in-the-repository.md)).
- **Java packages stay `io.ostrel.*`**, and `proto/ostrel/options.proto` is not touched. Maven coordinates and Java packages differ on purpose.
- The names SDKs send on the wire, `ostrel-rust`, `ostrel-java`, `ostrel-ts` and `ostrel-python`, are identifiers of the protocol, not package names, and do not change.

§30.1 and §4.1 are amended in the change that records this.

## Consequences

A user adds `io.github.naharoo:ostrel-sdk` and imports `io.ostrel.sdk`; the mismatch is explained here and in the guide. The maintainer must own the npm scope `@naharoo` and claim `io.github.naharoo` in the Central Portal before the first tag ([`docs/milestones/M9.md`](../milestones/M9.md)).
