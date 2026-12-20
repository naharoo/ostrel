# 1042. A port's fixtures are found at a path the matrix knows, so a port that builds them and leaves its row in the register fails

- Status: Accepted. Amended by [1028](1028-the-corrections-of-adrs-1001-1019-1042-and-1044-are-recorded-here-and-not-in-place.md): what the stale-row check reads; and by [1055](1055-a-register-row-records-a-cause-the-repository-is-read-for-and-the-sentence-a-reader-sees-is-written-from-it.md): the claim checked against the repository includes the row's cause
- Date: 2026-12-19

## Context

[ADR 1040](1040-the-cross-language-matrix-is-the-product-of-a-language-table-and-the-exchanges-and-every-cell-carries-a-verdict.md) gave the matrix a register of the languages that have no fixtures yet, and three failures that keep it honest: a fixture missing where no row records one, a path that is no file, and a row whose fixture exists. The third of these, the stale row, was read from the environment alone: the variable `OSTREL_POLYGLOT_<LANGUAGE>_<ROLE>`.

That leaves one way for the matrix to shrink in silence. A port lands, builds its two fixtures, and leaves its row in the register; nothing sets the variables, so the matrix reports a gap, stays green, and the port is never in the matrix. The register would then be a place where a language can be hidden by doing nothing, which is the failure mode this package exists to prevent.

## Decision

Each port's fixtures have a **canonical path** that the matrix looks at whether or not a variable names them:

    sdks/<language slug>/fixtures/caller
    sdks/<language slug>/fixtures/responder

relative to the root of the repository (`sdks/java/fixtures/caller`, `sdks/ts/fixtures/responder`, `sdks/python/fixtures/caller`). The path is an executable file, which that language's gate builds; a runtime that needs an interpreter puts a launcher script there, as [ADR 1041](1041-a-port-joins-the-matrix-with-two-executable-fixtures-that-speak-one-scripted-contract-on-their-command-line-and-standard-output.md) already requires.

A fixture is therefore looked for in this order: the variable, if it names anything; else the canonical path; and for Rust, which has no `sdks/` tree, the binary the suite builds beside itself. The variable stays, because the stamped builds of the support window ([ADR 0902](0902-sdk-unsupported-and-the-support-window-are-proven-from-an-embedded-node-that-drives-foreign-fixture-processes-and-cross-release-interop-waits-for-real-releases.md)) are fixtures at other paths, and because the continuous integration of a port may build elsewhere.

Two consequences follow, and both are the point:

- **A port joins the matrix by deleting its row and building two files at the canonical paths.** No variable, no job to wire, no change to the harness: the fixtures are found where the matrix already looks.
- **A port that builds the files and leaves its row fails the matrix**, as a stale row, naming the language, the role and the path, and asking for the row to be deleted. The register can no longer hide a language that exists.

## Consequences

The register's rows are now claims about the repository, not about one machine's environment, and the matrix checks them against the repository on every run. The cost is that the matrix reads the file system for up to six paths before a cell is planned, which is a handful of `stat` calls per test.

A port that builds its fixtures somewhere else and names them in the variables is still in the matrix, so the canonical path is a default and not a rule about where a build must put things.

## Alternatives considered

- **A variable listing the languages a run must cover.** It would catch the same hole, and it is one more thing a job can forget to set; a forgotten list is green again.
- **Leaving the stale check on the variables alone.** Rejected: it makes "do nothing" the way to leave a port out of the matrix.
