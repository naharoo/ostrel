# 0909. Each SDK language has its own quality gate, and just ready stays the Rust gate

- Status: Accepted
- Date: 2026-12-19

## Context

The definition of done ([`docs/milestones/README.md`](../milestones/README.md)) is shaped by Rust: `just ready` formats, lints, checks the crate dependency rule, tests, builds the docs and checks the licences. A Java, TypeScript or Python SDK needs the same bar in its own tools, and a gate that needs three more toolchains on every machine that runs `just ready` makes the Rust gate slower and fragile. Licences of every ecosystem are held to the policy of [ADR 0027](0027-licensing-and-dependency-policy.md) (permissive licences only).

## Decision

`just ready` stays the Rust gate. Each language has its gate: `just ready-java`, `just ready-ts`, `just ready-python`, and `just ready-all` runs `ready` and the three. CI runs every one, each on the floor of its language ([ADR 0906](0906-the-runtime-floors-are-java-21-node-22-and-python-3-11-and-the-continuous-integration-tests-each-floor.md)).

- **Java**: formatting by spotless with google-java-format; Error Prone and `javac -Werror` with the lint categories on; tests with JUnit 5; coverage with JaCoCo; the licences of the dependencies checked against the permitted list.
- **TypeScript**: formatting by prettier; eslint with typescript-eslint's strict, type-checked configuration; `tsc --strict` (and the flags that make it stricter: `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`); tests with vitest; coverage with c8 through vitest; licences by a checker over the lockfile.
- **Python**: formatting and lint by ruff; types by mypy in strict mode; tests with pytest; coverage with coverage.py; licences by a checker over the installed set.

Each gate fails on a deliberately failing placeholder test before the placeholder is removed (package 9a records that it saw each red). The configuration files of the three gates are quality configuration, as the Rust lint tables are: they change only with the maintainer's approval. Coverage is informational and per file, as for Rust. Every new dependency of every ecosystem is listed for the maintainer's approval with its licence.

## Consequences

A Rust change pays for no Java toolchain, and a Java change for no Rust gate beyond the build it touches. The cost is four gates and four sets of CI jobs, which the skeleton of 9a makes run from the first day.
