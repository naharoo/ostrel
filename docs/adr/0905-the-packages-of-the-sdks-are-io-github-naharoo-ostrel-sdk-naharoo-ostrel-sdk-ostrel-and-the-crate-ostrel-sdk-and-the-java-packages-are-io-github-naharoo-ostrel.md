# 0905. The packages of the SDKs are io.github.naharoo:ostrel-sdk, @naharoo/ostrel-sdk, ostrel and the crate ostrel-sdk, and the Java packages are io.github.naharoo.ostrel

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §30.1](../spec/30-sdks-codegen.md) and [§4.1](../spec/04-repository-crates-build.md) named the packages `io.ostrel:ostrel-sdk`, `@ostrel/sdk`, `@ostrel/testkit` and `ostrel` on PyPI, and `proto/ostrel/options.proto` set the `java_package` of its generated classes to `io.ostrel.options`. Maven Central grants a group `io.ostrel` only to whoever proves they own the domain `ostrel.io`, which the project does not; it grants `io.github.<account>` on proof of the GitHub account, which the maintainer has. npm names a scope after a user or an organisation, which the project does not hold as `ostrel`. On 2026-12-19 the maintainer chose the names below and stated that the project stays on `io.github.naharoo.*` permanently and will never use `io.ostrel`, so the code's namespace has no reason to differ from the Maven group. Nothing is deployed and no SDK is published, so the change of a name, including one that rewrites a content hash, is free now and would not be after the first publish.

## Decision

- Maven: `io.github.naharoo:ostrel-sdk` and `io.github.naharoo:ostrel-testkit`.
- **Java packages: `io.github.naharoo.ostrel.*`** (`io.github.naharoo.ostrel.sdk`, `io.github.naharoo.ostrel.testkit`, and `io.github.naharoo.ostrel.options` for the generated option classes), so that a Java package and a Maven coordinate agree.
- **The `java_package` of `proto/ostrel/options.proto` becomes `io.github.naharoo.ostrel.options`**, and [Appendix A](../spec/a-protobuf-files.md) says so. The file is in the import closure of every contract, so its canonical descriptor changes and with it **the content hash of every contract**. The decision accepts that on purpose, now, before the first publish: every golden, fixture and expected hash is updated to its new true value in the change that makes it, and no assertion is weakened or removed.
- npm: `@naharoo/ostrel-sdk` and `@naharoo/ostrel-testkit`.
- PyPI: `ostrel` (the test kit is the `testkit` extra, [ADR 0915](0915-the-python-test-kit-is-the-testkit-extra-of-the-ostrel-package.md)); the import name is `ostrel`.
- crates.io: `ostrel-sdk` (and the crates of [ADR 0908](0908-rust-publishes-ostrel-gateway-proto-ostrel-sdk-and-ostrel-codegen-the-internal-records-stay-in-an-unpublished-crate-and-the-rust-test-kit-stays-in-the-repository.md)).
- The names SDKs send on the wire, `ostrel-rust`, `ostrel-java`, `ostrel-ts` and `ostrel-python`, are identifiers of the protocol, not package names, and are not changed by this decision.

§30.1, §4.1 and Appendix A are amended in the change that records this.

## Consequences

A Java user adds `io.github.naharoo:ostrel-sdk` and imports `io.github.naharoo.ostrel.sdk`. Every content hash changes once; the repository records exactly one as a literal, that of `acme.orders.v1` in the golden stub (25 occurrences in one file, `76f11ea7…a1c612` becoming `9e7e3808…bdf4`), and computes every other at build time; nothing outside the repository holds one. The maintainer must own the npm scope `@naharoo` and claim `io.github.naharoo` in the Central Portal before the first tag ([`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md)).

## Alternatives considered

- **Keep `io.ostrel.*` as the Java packages with `io.github.naharoo:*` as the Maven group.** It would leave the hashes alone and put a namespace the project can never own into every user's imports; with the project staying on `io.github.naharoo` for good, the two names have no reason to differ.
