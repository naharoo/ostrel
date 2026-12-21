# SDKs

The Ostrel SDKs for Java, TypeScript and Python. The Rust SDK is the crate `ostrel-sdk` in [`crates/`](../crates); it is the reference whose behaviour every port has ([spec §30](../docs/spec/30-sdks-codegen.md)). Each language has a runtime and a test kit, and every SDK carries the version of the workspace ([ADR 0913](../docs/adr/0913-the-sdks-share-one-version-line-taken-from-the-workspace-version-and-a-script-checks-every-manifest.md)).

| Directory | Packages | Floor | Gate |
|---|---|---|---|
| [`java/`](java) | Maven `io.github.naharoo:ostrel-sdk` and `:ostrel-testkit`; Java packages `io.github.naharoo.ostrel.*` | Java 21 | `just ready-java` |
| [`ts/`](ts) | npm `@naharoo/ostrel-sdk` and `@naharoo/ostrel-testkit` | Node 22 | `just ready-ts` |
| [`python/`](python) | PyPI `ostrel`; the test kit is the `testkit` extra | Python 3.11 | `just ready-python` |

`just ready` stays the gate of the Rust workspace; `just ready-all` runs it, the three gates above, the check of the version line (`just sdk-versions`), the publishing scripts and the conformance suite as a port runs it (`just sdk-conformance rust`). CI runs each gate on its language's floor.

What each gate runs ([ADR 0909](../docs/adr/0909-each-sdk-language-has-its-own-quality-gate-and-just-ready-stays-the-rust-gate.md)):

- **Java**: spotless with google-java-format, `javac -Xlint:all -Werror` with Error Prone, JUnit 5, JaCoCo, javadoc with every doclint error, and the licences of the runtime classpath. Gradle comes from the committed wrapper.
- **TypeScript**: prettier, eslint with typescript-eslint's strict type-checked rules, `tsc --strict` (with `noUncheckedIndexedAccess` and `exactOptionalPropertyTypes`), vitest with V8 coverage, and the licences of the production dependency tree.
- **Python**: ruff format and ruff check, `mypy --strict`, pytest with coverage.py, and `pip-licenses` over the package installed without its extras.

The configuration of these gates (build files, lint and format settings, the allowed licences) is quality configuration: it changes only with the maintainer's approval, as the Rust lint tables do.

The wire names the SDKs send, `ostrel-java`, `ostrel-ts` and `ostrel-python`, are identifiers of the protocol and are not package names. The example contracts every SDK's fixtures and generated stubs use are in [`proto/examples/`](../proto/examples).
