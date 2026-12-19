# 0905. The packages of the SDKs are io.github.naharoo:ostrel-sdk, @naharoo/ostrel-sdk, ostrel and the crate ostrel-sdk, and the Java packages stay io.ostrel

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §30.1](../spec/30-sdks-codegen.md) and [§4.1](../spec/04-repository-crates-build.md) named the packages `io.ostrel:ostrel-sdk`, `@ostrel/sdk`, `@ostrel/testkit` and `ostrel` on PyPI. Maven Central grants a group `io.ostrel` only to whoever proves they own the domain `ostrel.io`, which the project does not; it grants `io.github.<account>` on proof of the GitHub account, which the maintainer has. npm names a scope after a user or an organisation, which the project does not hold as `ostrel`. On 2026-12-19 the maintainer chose the names below. Java packages are a separate question from Maven coordinates: the generated option classes of `proto/ostrel/options.proto` live in `io.ostrel.options` (its `java_package`), and the runtime and the test kit would live in `io.ostrel.sdk` and `io.ostrel.testkit`.

## Decision

- Maven: `io.github.naharoo:ostrel-sdk` and `io.github.naharoo:ostrel-testkit`.
- npm: `@naharoo/ostrel-sdk` and `@naharoo/ostrel-testkit`.
- PyPI: `ostrel` (the test kit is the `testkit` extra, [ADR 0915](0915-the-python-test-kit-is-the-testkit-extra-of-the-ostrel-package.md)); the import name is `ostrel`.
- crates.io: `ostrel-sdk` (and the crates of [ADR 0908](0908-rust-publishes-ostrel-gateway-proto-ostrel-sdk-and-ostrel-codegen-the-internal-records-stay-in-an-unpublished-crate-and-the-rust-test-kit-stays-in-the-repository.md)).
- **Java packages stay `io.ostrel.*`**, and the `java_package` of `proto/ostrel/options.proto` is not changed. The mismatch between the package namespace and the Maven coordinate is accepted, and it is normal: a Maven group is a claim on a registry namespace and must be owned, whereas a Java package is only a name inside the code and needs no domain. The decision holds on merit:
  - `io.ostrel` is the product's own namespace in code, where `io.github.naharoo.*` would put one person's account into every import of every user;
  - it survives a later move of the GitHub account or organisation (the Maven group would change then, as the coordinates of a project do; every import in every user's code would not);
  - `io.ostrel` as a Maven *group* would need ownership of the `ostrel.io` domain, which is the only reason the coordinates are not the packages.
- The names SDKs send on the wire, `ostrel-rust`, `ostrel-java`, `ostrel-ts` and `ostrel-python`, are identifiers of the protocol, not package names, and are not changed by this decision.

§30.1 and §4.1 are amended in the change that records this.

## Consequences

A user adds `io.github.naharoo:ostrel-sdk` and imports `io.ostrel.sdk`; the mismatch is explained here and in the guide. The maintainer must own the npm scope `@naharoo` and claim `io.github.naharoo` in the Central Portal before the first tag ([`docs/milestones/M9.md`](../milestones/M9.md)).
