# 1044. The fixtures of the matrix are built by a recipe of the matrix, and a port's fixtures are a program of its own beside its SDK

- Status: Accepted. Amended by [1046](1046-the-corrections-of-adrs-1001-1019-1042-and-1044-are-recorded-here-and-not-in-place.md): the recipe is read too
- Date: 2026-12-20

## Context

[ADR 1042](1042-a-port-s-fixtures-are-found-at-a-path-the-matrix-knows-so-a-port-that-builds-them-and-leaves-its-row-in-the-register-fails.md) fixed where a port's fixtures are found, and said in passing that "that language's gate builds" them. Landing the first port after Rust showed what that sentence costs.

The gate of the Python SDK is `sdks/python/ready.sh`, which runs on a job of its own, on a checkout of its own, and leaves nothing behind for the job that runs the end-to-end tests. A fixture built there is not a fixture the matrix can start. Were the fixture build put in that gate, a run of the matrix would depend on a job it does not depend on, and a green gate would still leave every Python cell unable to start a participant.

The second question the port settled is what the two executables are. The example tests of the Python SDK import the generated stub from a temporary directory inside a pytest fixture. The matrix cannot: it starts a process, with no environment of ours, and reads its standard output.

## Decision

**The matrix owns the build of its fixtures.** `just polyglot-fixtures` builds the fixtures of every ported SDK, and a port adds one line to it when its fixtures land. Anything that asks for the matrix runs that recipe first: the end-to-end job of continuous integration does, before `just e2e`, and a local run that opts in with `OSTREL_E2E_POLYGLOT` is told to by `docs/TESTING.md`. A run that forgets it does not shrink the matrix — the cell fails by naming the path it looked at, which is what ADR 1042 built.

**A port's fixtures are a program of its own**, beside its SDK and not inside its test suite: `sdks/<slug>/fixtures/` holds the sources of the two programs, and the build writes the launcher at the canonical path and whatever generated code the program needs next to it. For Python that is `sdks/python/fixtures/matrix/` (the two programs and the table they share), `sdks/python/fixtures/generated/` (the messages `protoc` writes, beside the committed golden stub of `acme.orders.v1`), and a launcher at `sdks/python/fixtures/{caller,responder}` that puts the three on `PYTHONPATH` and runs the module. Only the sources are committed; the generated code and the launchers are not.

A fixture build makes whatever it needs to run, rather than requiring the SDK's gate to have run first: `scripts/build-fixtures.sh` creates the virtual environment when there is none.

## Consequences

The end-to-end job now needs `protoc` and a Python interpreter, which it did not before. That is the price of a matrix with a real port in it, and it is paid once per language rather than once per cell.

The recipe is the one place that lists the ported languages' builds, so it is the file a port touches besides the register — and the register's own test still reads the repository, so the two cannot drift apart without a failure.

## Alternatives considered

- **Building the fixtures from the SDK's own gate.** Rejected above: the gate runs on another job, and its artefacts are not where the matrix runs.
- **Building the fixtures inside the test, before a cell runs.** It would make the matrix's own suite responsible for four toolchains, lengthen every cell, and hide a broken build inside a test's output. The matrix starts participants; it does not build them.
- **Committing the generated messages.** They are derived from a proto in this repository by a tool this repository pins, and a committed copy is one more thing to keep true. The golden stub is already committed for a reason of its own: it is the output the codegen is tested against.
