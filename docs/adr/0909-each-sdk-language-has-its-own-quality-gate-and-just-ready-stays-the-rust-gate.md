# 0909. Each SDK language has its own quality gate, and just ready stays the Rust gate

- Status: Accepted. Amends [0027](0027-licensing-and-dependency-policy.md)
- Date: 2026-12-19

## Context

The definition of done ([`docs/milestones/README.md`](https://github.com/naharoo/ostrel/blob/012eb0985/docs/milestones/README.md)) is shaped by Rust: `just ready` formats, lints, checks the crate dependency rule, tests, builds the docs and checks the licences. A Java, TypeScript or Python SDK needs the same bar in its own tools, and a gate that needs three more toolchains on every machine that runs `just ready` makes the Rust gate slower and fragile. Licences of every ecosystem are held to the policy of [ADR 0027](0027-licensing-and-dependency-policy.md) (permissive licences only), which this decision amends for one category.

## Decision

`just ready` stays the Rust gate. Each language has its gate: `just ready-java`, `just ready-ts`, `just ready-python`, and `just ready-all` runs `ready` and the three. CI runs every one, each on the floor of its language ([ADR 0906](0906-the-runtime-floors-are-java-21-node-22-and-python-3-11-and-the-continuous-integration-tests-each-floor.md)).

`just ready-all` also plays the conformance suite through `just sdk-conformance <lang>`, the command a port's own gate runs. `just ready` already plays every shipped scenario against the Rust driver, but it does so from the library: the command, its driver and scenario arguments, its exit status and its JUnit report are what every port and the CI job depend on and what nothing else exercises, so a gate that never runs it would let the entry point of the suite rot while the suite itself stays green. It costs one run of binaries `ready` has already built.

- **Java**: formatting by spotless with google-java-format; Error Prone and `javac -Werror` with the lint categories on; tests with JUnit 5; coverage with JaCoCo; the licences of the runtime classpath checked against the permitted list.
- **TypeScript**: formatting by prettier; eslint with typescript-eslint's strict, type-checked configuration; `tsc --strict` (and the flags that make it stricter: `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`); tests with vitest; coverage with the V8 provider of vitest (`coverage-v8`), which reads the same engine counters `c8` does and, unlike `c8` wrapped around a run, sees the sources vitest transforms in memory; licences by a script over the production dependency tree.
- **Python**: formatting and lint by ruff; types by mypy in strict mode; tests with pytest; coverage with coverage.py; licences by `pip-licenses` over the package installed without its extras into a clean environment.

Each gate fails on a deliberately failing placeholder test before the placeholder is removed (package 9a records that it saw each red). The configuration files of the three gates are quality configuration, as the Rust lint tables are: they change only with the maintainer's approval. Coverage is informational and per file, as for Rust. The licence check covers **what ships**: the runtime classpath of each Java module, the production dependency tree of each npm package, and the Python package installed without its extras; each is held to the permissive list of [ADR 0027](0027-licensing-and-dependency-policy.md). Build and test tooling is not linked into a published package and is not held to the list (JUnit and JaCoCo are EPL-2.0, which the list does not name); a tool with a copyleft licence that ships nothing is still reviewed when it is added.

**Amendment of ADR 0027 (maintainer's decision, 2026-12-19).** The licences MPL-2.0 and PSF-2.0 are permitted for test-only dependencies and for the dependencies of an extra, that are never modified and never linked into the product, which is the category of the Python `testkit` extra (`certifi` is MPL-2.0, `typing_extensions` is PSF-2.0, both reached through `testcontainers`). The permitted list of ADR 0027 is extended by these two licences for that category and no other: the product's own shipped dependencies keep the permissive-only list, and a licence outside both lists (a copyleft one, or an unknown one) fails in either category. The check is enforced: `sdks/python/scripts/check-licenses.sh` installs the package without extras and holds it to the permissive list, installs `.[testkit]` into an environment of its own and holds it to the permissive list plus the two, and `check-licenses-test.sh` runs it against fixture projects (an MPL dependency in the extra passes, one that ships fails, a GPL one in the extra fails). A later extra is held to the list when the port that adds its dependencies adds it.

## Consequences

A Rust change pays for no Java toolchain, and a Java change for no Rust gate beyond the build it touches. The cost is four gates and four sets of CI jobs, which the skeleton of 9a makes run from the first day.
