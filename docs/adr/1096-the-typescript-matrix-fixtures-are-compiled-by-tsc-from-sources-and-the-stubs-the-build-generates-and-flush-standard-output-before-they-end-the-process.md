# 1096. The TypeScript matrix fixtures are compiled by tsc from sources and the stubs the build generates, and flush standard output before they end the process

- Status: Accepted. Amended by [1104](1104-the-typescript-gate-generates-the-fixture-stubs-it-lints-so-a-fresh-checkout-resolves-their-types.md)
- Date: 2026-12-21

## Context

[ADR 1044](1044-the-fixtures-of-the-matrix-are-built-by-a-recipe-of-the-matrix-and-a-port-s-fixtures-are-a-program-of-their-own-beside-its-sdk.md) asks for a program of their own beside the SDK, with generated code beside it that is not committed. The TypeScript SDK is a package of a workspace that is built to `dist`, and the example stubs already have a generator in `checks/` that writes more than a fixture needs and into a directory the checks own.

A TypeScript client keeps its connection open, so a caller that finished its exchange does not end by itself, and a process ended with `process.exit` before the pipe behind standard output has taken a write loses the end of the transcript.

## Decision

**The fixtures are `sdks/ts/fixtures/src`**, type-checked by their own `tsconfig.json` and linted and formatted with the workspace. `sdks/ts/scripts/build-fixtures.sh` installs the dependencies where `node_modules` has none (it replaces nothing where `npm run ready` has installed them), builds the SDK, generates the stubs of the example contract (`scripts/generate-fixture-stubs.sh`: messages by `protoc` and `protoc-gen-es` into `fixtures/generated`, the golden stub beside them), compiles everything with `tsc` into `fixtures/dist`, and writes `fixtures/caller` and `fixtures/responder`, two shell files that run the compiled program with `node`. The generated code, the compiled program and the launchers are not committed. The script is the TypeScript line of `just polyglot-fixtures`.

**A fixture ends through `exitAfterFlush`**, which waits for a write to standard output to be taken before it ends the process with the code the fixture decided on. The caller needs the exit because the client has no close, and the flush is why the exit is safe.

**The responder drains on `SIGTERM`** by aborting the signal it serves until, and prints `ready` or `not ready` from the readiness of that same serve, the SDK's own.

## Consequences

The fixtures compile against the SDK as published in the workspace, so a break of the SDK's surface breaks the fixtures' build before it breaks a cell. The matrix needs Node 22.13 or later and `protoc` on a machine that asks for TypeScript's cells. A diagnostic goes to standard error and never to the transcript.

## Alternatives considered

- **Reusing `checks/generate.mjs`.** It would couple the fixtures to a directory the checks own and to contracts they need and the fixtures do not.
- **Running the sources with a TypeScript loader.** It would add a runtime dependency to a fixture that the SDK's own users do not have.
