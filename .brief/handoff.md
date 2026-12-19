# 9g handoff — stage 2 parked

Written when M9 cut parallelism to two agents. Nothing of 9g is running: no watcher, no queued job, no
container (the build slot's container `ostrel-build-m9g-85455` ended with the harness run below).

## Where the branch is

- Branch `wp/m9g`, tip `b881a3a63` — *feat(e2e): the support window is proven by moving the release a node
  serves, in every verdict, against the sdk as it is built*.
- The working tree is clean. `wp/m9` was merged in at `dc03fda70` before stage 2 began, so the branch carries
  9b, 9c and 9h.

## What is committed

Stage 1 (unchanged, green at 94 polyglot tests): ADRs 1040, 1041, 1042, the `polyglot` module, the Rust
fixtures, `tests/e2e/polyglot.rs`.

Stage 2, in `b881a3a63`:

- **ADR 1043** — the support window is proven by moving the release a node serves, and a participant's stamp
  is the version its build announces. `SDK_VERSION` is a constant of the crate, no build overrides it, and no
  flag is added that would let an SDK announce a version it was not built at; the window is a relation between
  two versions and the node's release is the half a test can move, which reaches every verdict.
- `src/polyglot/window.rs` + `window_test.rs` — the stamp, the four cases (`Inside`, `Deprecated`,
  `BelowTheWindow`, `OfAnEarlierLine`), each case's release derived from the stamp and the configured window
  and checked against the real `SupportWindow`, and the refusal text taken from `Rejection::SdkUnsupported`.
- `src/polyglot/refusal.rs` + `refusal_test.rs` — the message the node gave, read out of what the Rust SDK
  reports: `ServeError::Refused` for a Session, the detail of a `REJECTED` outcome for a call.
- `tests/e2e/polyglot_window.rs` — 16 cells (language × case) generated from the product with a product check,
  plus 4 readings of the `Welcome` at the wire which need no fixture of any language and always run.
- `participants::attempt_of` (a caller that was refused is an attempt, not a broken run),
  `expectations::{refused, check_against}`, the two fixtures printing the node's own message,
  `ostrel-config` as a dependency and the testkit's `node` feature in `ostrel-e2e`.
- `docs/TESTING.md`, `docs/milestones/M9.md` (stage 2, the port's obligations, acceptance clause 3),
  `docs/adr/README.md`.

## The numbers

Run on the tip, in the build slot:

- `cargo clippy -p ostrel-e2e --all-targets --all-features -- -D warnings`: clean. `cargo fmt --check`: clean.
- `cargo nextest run -p ostrel-e2e --lib -E 'test(/polyglot::/)'`: **105 passed**.
- `OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e -E 'test(/^polyglot_window::/)'`: **22 passed**
  (4 Rust cells, 12 cells reporting their language's gap, the product check, 4 wire readings, the wire check).
- Stage 1's matrix is untouched and was last green at 94.

### The mutation run

Log: **`.brief/mutation-stage2.txt`** (raw, unfiltered, 1.3 MB; every selection is bracketed by its
`=== <what>` header and its own `exit=` line, so the outcomes below can be re-derived from it).
Harness: `.brief/mutate-stage2.sh`.

| Mutation | Selections | Outcome | Named tests that reported it |
|---|---|---|---|
| A deprecated case whose release in fact supports the stamp | unit (14 ran), wire (1 ran) | **CAUGHT ×2** | `every_case_is_a_release_the_window_treats_as_the_case_says` (+4 more), `a_session_below_the_window_of_a_release_is_welcomed_as_deprecated` |
| A release below the window that in fact serves the stamp | cells (2 ran) | **CAUGHT** | `rust_below_the_window`, `a_session_below_what_a_release_serves_is_refused` |
| A responder that says its own words instead of the node's | unit (8 ran), cell (1 ran) | **CAUGHT ×2** | `what_a_fixture_says_of_a_refusal_is_the_message_alone`, `rust_of_an_earlier_line` |
| A caller that says its own words instead of the refused outcome's detail | unit (8 ran), cell (1 ran) | **CAUGHT ×2** | `the_message_of_a_call_the_node_described_is_the_nodes_own`, `rust_below_the_window` |

**14 scored selections: 7 CAUGHT, 7 controls PASSED, 0 SURVIVED, `INDETERMINATE = 0`.** A kill was counted
only where a named test was reported FAILED, never from an exit code alone; exits 124, 137 and 143 would have
been INDETERMINATE and none occurred among the scored selections.

**One thing the run did not finish.** The slot's own 3000 s bound killed the container after the last scored
selection, while the harness was printing `git status` (which fails inside the container anyway: the worktree
has no `.git` there). The wrapper's exit is therefore 124. It followed every scored selection, so no outcome
above rests on it — but the run as a whole is "complete through its last mutation and stopped at its epilogue",
not "exited 0", and that is how it should be quoted.

### The canaries, and what each does and does not establish

- **Tree canary (which tree ran).** The two test binaries were hashed before and after each mutation. In every
  section the mutated and the restored binaries differed, so each mutation was compiled in and compiled out:
  the stale-artefact trap of stage 1 did not recur. The harness *also* asserted "restored == original" and
  reported `THE HARNESS IS BLIND` on the first section: the unit binary hashes matched exactly, the end-to-end
  one did not. The cause is that a debug relink of this workspace is not byte-for-byte reproducible, not a
  stale artefact — so **that half of the canary is a false alarm of the harness, and it is not evidence that
  the restored tree ran.** `.brief/mutate-stage2-v2.sh` replaces it with a hash of the *source* before and
  after the restore. It is written and **has not been run**.
- **Assertion canary (that the selection can fail).** `mutate-stage2.sh` has none; this run therefore does not
  carry one. What stands in its place, weaker and worth naming as such: every selection recorded how many
  tests it ran (14, 8, 2, 1 — never zero), which excludes the "matched nothing" failure mode, and each
  mutation produced a *named* failure through the very selection its control then passed. The dedicated
  canary — `WindowCase::Inside` reporting `Deprecated`, which must be killed by
  `every_case_is_a_release_the_window_treats_as_the_case_says` through the same selection — is in the v2
  harness, unrun.
- Neither canary says the suite is complete. They say which tree ran and that the selections are live.

## The exact next action

1. Apply `.brief/next-stamp-check.patch` to `crates/ostrel-e2e/tests/e2e/polyglot_window.rs` and run
   `OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e -E 'test(/^polyglot_window::/)'`. The patch reads
   the node's own `/api/v1/registrations` in every serving cell and asserts the responder announced exactly
   `<sdk name>/<stamp>`, which turns "a participant's stamp is the version its build announces" from an
   assumption into something the node checked. It compiles (the mutation run built it) but **no serving cell
   has ever exercised it**, so it is deliberately not on the branch.
2. Run `.brief/mutate-stage2-v2.sh` in the slot (about 45 minutes) and quote its `OUTCOME`/`CANARY`/`TOTALS`
   lines: it scores timeouts as INDETERMINATE, counts a kill only by a named failing test, and carries both
   canaries. Until it has run, the stage-2 mutation evidence is the table above with the two caveats named.
3. Then `just ready` on the tip, in the slot, before the package is called done.

## What stages 2 and 3 still need from the ports

- The **cross-language cells** of the matrix and of the window wait only on fixtures: an executable
  `sdks/<language>/fixtures/{caller,responder}` per port, the two refusal lines of ADR 1043, and that
  language's row deleted from `crates/ostrel-e2e/src/polyglot/register.rs`. Nothing in the harness changes.
  Python first lights up `python_calls_python`, `python_calls_rust`, `rust_calls_python` and the four
  `python_*` window cells; Java the same.
- **Stage 3** (the acceptance clauses, `examples/m9`, the demo) is untouched. Clause 1 needs the matrix cells
  of at least two ports; clause 3 is already proven for Rust by `polyglot_window` and gains each port for
  free; clauses 5 and 6 are 9h's and the maintainer's, by design.
- Nothing in stage 2 is blocked on a port: the window is proven Rust↔Rust today.
