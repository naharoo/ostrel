# 1059. A link resolves only to an entry the walk read, compared exactly, so the gate gives one verdict on every platform

- Status: Accepted
- Date: 2026-12-21

## Context

The link check asked the filesystem whether a target exists. On macOS and on the dev container's bind mount the filesystem is case-insensitive, so `[x](../ADR/README.md)` passed there and failed on the case-sensitive CI runner; a Markdown file found only by that question never had its anchor read; and a link into `target/`, `lcov.info` or `node_modules` passed wherever a build had run, though a fresh clone holds none of them.

## Decision

- The walk records every file and directory it reads, under the same ignore rules as before plus the files the repository ignores by name (`lcov.info`, `.DS_Store`), as the set of entries the repository carries. `check` resolves a target against that set and against the Markdown files read, never against the filesystem, so a name matches only with the case it has in its directory, and a Markdown file is always found by its text and has its anchors read.
- A link into a directory the walk skips (`target`, `dist`, `coverage`, `capture`, `.brief`, `node_modules`, `build`, `.gradle`, `.venv`) or to an ignored file is a missing file, because a fresh clone holds none of it. Symbolic links are entries and are not followed.
- The tests give `check` the entries as data, so the verdict cannot depend on the platform the tests run on; a double that models a case-insensitive filesystem is not needed because nothing consults a filesystem.
- Untracked files that are not in an ignored directory are still carried: git is unavailable in the dev container, and a stray file is visible at its author's desk. The repository-wide test in `xtask/tests/cli.rs` reads the checkout and says so.

## Consequences

Case-only mismatches that passed locally are now failures everywhere, and links into build output are failures. The ignore list is a copy of the repository's ignore rules that must be kept in step by hand; a file the repository ignores that is not in the list is carried.
