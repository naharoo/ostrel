# 0812. Tests that read the registry of announced loops run under nextest, which is the repository's only supported runner

- Status: Accepted
- Date: 2026-12-19

## Context

The loops that the harness moves a manual clock for announce under one slot for each label in `Waits::process()`, the registry of the process, which was made for the end-to-end harness's node binary: one node in one process. Two nodes in one process write the same slot, so a test that waits for "the reaper of attempt leases asleep" reads whichever node wrote it last. Under `cargo test -p ostrel-testkit --lib node_draws_test -- --test-threads 16` three or four of thirteen tests stall; each passes under nextest, which runs every test in a process of its own, and at one thread. The family is wider: every test that reads `Waits::process()`.

## Decision

- Nextest is the only supported runner of this repository's tests. Every recipe of the `justfile` that runs tests runs nextest (`just test`, `just test-crate`, `just conformance`, `just e2e`, `just ready`), apart from the doc tests (`cargo test --doc`), which read no registry of loops; CI runs the same recipes, and `docs/TESTING.md` says so. A test that is exact only in a process of its own is exact where the repository runs it.
- Per-node sets of announced loops are not built: the change touches every announcing site and the harness's reads of them (`Cluster::until_asleep` and its kin) to make a runner work that nobody is asked to use.
- `docs/TESTING.md` says that the wait registry assumes a process per test and that `cargo test` is not a supported runner of those tests. The row is deleted.

## Consequences

A contributor who runs `cargo test` on those tests at many threads sees stalls the repository's gate never sees; the document says why.

## Alternatives considered

- Per-node announcement sets: a large change to every announcing site for a runner that is not used.
