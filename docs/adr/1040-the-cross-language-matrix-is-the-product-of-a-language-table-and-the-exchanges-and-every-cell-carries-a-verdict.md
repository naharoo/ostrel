# 1040. The cross-language matrix is the product of a language table and the exchanges, and every cell carries a verdict

- Status: Accepted. Amended by [1055](1055-a-register-row-records-a-cause-the-repository-is-read-for-and-the-sentence-a-reader-sees-is-written-from-it.md): a row records a cause, and the reason a verdict prints is written from it
- Date: 2026-12-19

## Context

M9's first acceptance clause asks that each SDK as caller against each SDK as responder passes for every Exchange Pattern and for Broadcast. Four languages give sixteen pairs, and five exchanges (the four Exchange Patterns under Unicast, and request-response under Broadcast) give eighty cells.

Three forces shape the machinery:

- The ports arrive one after another. When the matrix is first built only the Rust SDK is complete, so most cells cannot run. A matrix that quietly runs the cells it can and reports success is worthless, and it is the easiest kind of check to write.
- [ADR 0911](0911-the-polyglot-end-to-end-module-fails-where-a-toolchain-is-missing-in-continuous-integration-and-is-opt-in-by-an-environment-variable-elsewhere.md) already decided what a *missing toolchain* does: fail in continuous integration, skip locally unless `OSTREL_E2E_POLYGLOT=1` is set. It did not decide what a *language with no SDK yet* does, which is a fact of the repository, not of the machine.
- Adding a port must be adding a row. A port that forces the harness to be reworked will be bolted on beside it instead.

## Decision

The matrix lives in the module `polyglot` of `ostrel-e2e` and is computed, never written out by hand.

**The axes are tables.** `Language::ALL` holds the four languages; `Exchange::ALL` holds the five exchanges, each naming the op of `acme.orders.v1` it is called through and the scripted transcript its caller must print. The scenario file generates one test per pair from `Language::ALL`, so the sixteen pairs are the product by construction and cannot be partial; a pair that runs asserts that it ran exactly `Exchange::ALL`, so a cell cannot be dropped inside a pair either.

**Every cell has a verdict, and a verdict is said out loud.** A pair is planned before it is run, and the plan is one of:

- *Run*: both participants exist; the pair runs every exchange.
- *Not yet ported*: a language of the pair is in the register of gaps, a table in the source with one row per language and the reason it is not in the matrix. The verdict names the language and the reason on standard error, and the test ends.
- *Skipped*: the machine did not ask for the matrix (no `CI`, no `OSTREL_E2E_POLYGLOT=1`). The verdict says which variable turns it on, as the Keycloak scenarios do.
- *A failure*: a language that is **not** in the register of gaps whose fixture is missing, an unreadable fixture path, and a language that **is** in the register whose fixture exists. The last of these keeps the register honest: a port that landed and did not delete its row fails the matrix instead of hiding behind it.

So the matrix shrinks in exactly one place, the register of gaps, and shrinking is visible in the output of the run. **A port joins the matrix by deleting its row** and providing the two fixtures of [ADR 1041](1041-a-port-joins-the-matrix-with-two-executable-fixtures-that-speak-one-scripted-contract-on-their-command-line-and-standard-output.md); nothing else in the harness changes.

**A language is described, not special-cased.** A language is its wire name (the `ostrel-sdk` name its SDK sends, which [ADR 0918](0918-the-sdk-name-and-version-of-the-header-and-of-the-hello-agree-in-every-sdk-and-a-harness-scenario-pins-it.md) pins), its slug, and the environment variable that names each of its two fixture executables (`OSTREL_POLYGLOT_<LANGUAGE>_<ROLE>`). Rust is described the same way; its two fixtures are binaries of `ostrel-e2e`, so the scenario hands their paths in from `CARGO_BIN_EXE_…` instead of reading a variable, and they are subject to the same checks.

**What a cell proves is a transcript, and the transcript names the runtime that answered.** Every scripted answer carries the responder's own SDK name, so a cell that was served by something other than the responder it names fails. Comparing transcripts is a pure function of the exchange, the responder's language and the groups, tested on its own: every way a transcript can be wrong (short, long, out of order, another runtime, a missing branch) has a case, which is how the matrix's own ability to fail is shown without running it.

**Mixed versions (the second stage) extend the same description.** A participant is a language, a role and a *stamp*: the version its SDK announces, `None` meaning the version it was built at. [ADR 0902](0902-sdk-unsupported-and-the-support-window-are-proven-from-an-embedded-node-that-drives-foreign-fixture-processes-and-cross-release-interop-waits-for-real-releases.md) proves the support window from an embedded node serving a chosen release against fixtures stamped at other versions; those cells are therefore the same fixtures under a second environment variable per language and role, naming a fixture executable built with its SDK stamped at a named version, and the axis of the window scenarios is (language, stamp) rather than (caller, responder). The exchange, the transcript and the verdict machinery are unchanged. Which version a stamped fixture is built at, and how each port builds one, is settled by the stage that builds it; for Rust the version is a constant of the crate (`SDK_VERSION`), so a stamped Rust fixture is a build of the crate at another version and not a flag.

## Consequences

The matrix cannot report success while running one cell: the pairs are the product, a pair that runs runs every exchange, and every cell that does not run says why in the output. The cost of a port is a row deleted, two executables, and the two variables set in the end-to-end job of continuous integration so that the job finds them; the cost of forgetting to delete the row is a failing matrix, and the cost of deleting it without wiring the job is a failing matrix too, which is the right way round in both directions.

The register of gaps is a second place where the state of the milestone is written down, beside [`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md). It is kept short on purpose: one line per language, deleted by the package that lands the port.

Eighty cells over sixteen clusters is more end-to-end time than any other module of the suite. The pairs are separate tests, so the suite's partitions spread them; a pair that is not ported costs nothing, which is what most pairs cost until the ports land.

## Alternatives considered

- **One test that loops over every cell.** One failure hides the rest, the partitions cannot spread it, and the loop is exactly the shape that silently runs what it can.
- **Skip a cell whose language has no SDK.** Indistinguishable in the output from a cell that was not reached, and nothing fails when the port lands and the matrix is not extended.
- **Let a missing fixture reduce the matrix.** Rejected by ADR 0911 for a missing toolchain, and rejected here for the same reason: the matrix that reduces itself is the matrix nobody runs.
