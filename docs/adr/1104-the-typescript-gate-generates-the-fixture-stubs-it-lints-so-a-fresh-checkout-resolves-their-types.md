# 1104. The TypeScript gate generates the fixture stubs it lints, so a fresh checkout resolves their types

- Status: Accepted. Amends [1096](1096-the-typescript-matrix-fixtures-are-compiled-by-tsc-from-sources-and-the-stubs-the-build-generates-and-flush-standard-output-before-they-end-the-process.md)
- Date: 2026-12-22

## Context

The matrix fixtures of the TypeScript SDK import the stubs of the example contract from `sdks/ts/fixtures/generated`, which is not committed. `npm run ready` linted them with type-aware rules but generated nothing, so the lint passed wherever an earlier `just polyglot-fixtures-ts` had left the stubs and failed on a fresh checkout: every import resolved to nothing and `ready-ts (Node 22.13)` reported 77 `no-unsafe-*` errors, all in `fixtures/src/caller.ts` and `fixtures/src/responder.ts`. Removing `fixtures/generated` from a tree where the gate passed reproduced the same 77 errors. The Python gate already builds its fixtures first, and the Java fixtures' Gradle tasks produce their own stubs.

## Decision

The gate produces what it lints. `scripts/generate-fixture-stubs.sh` writes `fixtures/generated` (messages by `protoc-gen-es`, the Ostrel clients from the codegen golden file); `npm run ready` runs it as `fixtures:stubs`, after `build` and before `lint`; `scripts/build-fixtures.sh` calls the same script, so the stubs have one home. `npm run ready` then runs `fixtures:typecheck`, `tsc -p fixtures/tsconfig.build.json --noEmit`, so the fixtures are type-checked as the build compiles them: eslint's `no-unsafe-*` rules do not flag a wrong-typed argument to a resolvable function, and with a number passed for a string field in `fixtures/src/caller.ts` `ready-ts` still passed before this step and fails with TS2322 after it. The lint, the tsconfig project and the eslint ignores are unchanged: the types are resolved, not excused.

## Consequences

`ready-ts` needs `protoc` on the path, which the CI job already installs for `check:golden` and a developer's `just ready-ts` already needed for the same check. The cost is one `protoc` run of well under a second. A gate that lints generated code and does not produce it is a defect to find in review.

## Alternatives considered

- Lint the fixtures in `polyglot-fixtures-ts` instead of `ready-ts`: leaves the fixture sources outside the SDK's gate, and the eslint project would have to be split.
- Commit the generated stubs: the repository keeps no generated fixture code, and the stubs would drift from the contract.
