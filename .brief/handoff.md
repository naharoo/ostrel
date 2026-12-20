# 9g handoff — stage 2 complete, parked before the Python fixtures land

The next session needs nothing from the conversation this was written in. Nothing of 9g is running: the
container was killed and the check is quoted at the end of this note.

## The branch

- Tip **`b2421d622`** — *test(e2e): the stamp a cell is derived from is the one the node saw the responder
  announce* (plus the commit of this note on top).
- `git status --porcelain` at the time of writing: clean but for `.brief` (which `.gitignore` excludes; the
  files worth keeping are force-added in the commit of this note).
- **`wp/m9` is merged in**, at merge commit **`7100634af`** (*Merge branch 'wp/m9' into wp/m9g*), which brought
  `wp/m9`'s `61d135c61` — the conformance harness mechanism (3) and the SDK's `Ended::Stopped` /
  `Broken::NoWelcome` additions. The merge was clean (no conflicts) and the gate below ran after it.
- `wp/m9f` is **not** merged. It has to be, for the Python fixtures: they import `ostrel` and there is no
  Python SDK on this branch. That merge is the next session's first move.

## The stamp-check patch: applied, and it ran

`.brief/next-stamp-check.patch` is **applied and committed** (`b2421d622`). It reads the node's own
`/api/v1/registrations` in every serving cell and asserts the responder's row says exactly
`<sdk name>/<stamp>`.

- `OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked -E 'test(/^polyglot_window::/)'`
  → **22 tests run: 22 passed, 1529 skipped** (`.brief/window2.txt`). The two cells that exercise the new
  assertion are `polyglot_window::rust_inside_the_window` and `polyglot_window::rust_deprecated`; the other
  Rust cells (`rust_below_the_window`, `rust_of_an_earlier_line`) are refusals and do not reach it.
- `cargo clippy -p ostrel-e2e --all-targets --all-features --locked -- -D warnings` → **0**
  (`.brief/clippy3.txt`). The first attempt was 101: `indexing_slicing` on `listed["items"]`, fixed with
  `.get("items")` before the commit.
- `cargo nextest run -p ostrel-e2e --lib -E 'test(/polyglot::/)'` → **105 passed** (`.brief/unit3.txt`).

## `mutate-stage2-v2.sh`: run, raw log `.brief/mutation-stage2-v2.txt`

It **ran to completion** on the tip (613 lines, raw, unfiltered, committed). Verbatim, every `OUTCOME`,
`CANARY` and `TOTALS` line it printed:

```
OUTCOME CAUGHT: canary: the window selection can fail (exit=100, tests run=14) failed: polyglot::window::window_test::a_release_that_serves_the_stamp_admits_it polyglot::window::window_test::every_case_is_a_release_the_window_treats_as_the_case_says polyglot::window::window_test::the_verdict_of_a_case_is_the_same_for_every_language
CANARY behaviour held: every_case_is_a_release_the_window_treats_as_the_case_says reported the break
OUTCOME CAUGHT: 1a. the derivation of the releases (exit=100, tests run=14) failed: polyglot::window::window_test::a_deprecated_release_is_the_first_minor_past_the_window polyglot::window::window_test::a_release_that_serves_the_stamp_admits_it polyglot::window::window_test::every_case_is_a_release_the_window_treats_as_the_case_says polyglot::window::window_test::no_two_cases_name_the_same_release polyglot::window::window_test::the_verdict_of_a_case_is_the_same_for_every_language
OUTCOME CAUGHT: 1b. the welcome read at the wire (exit=100, tests run=1) failed: polyglot_window::a_session_below_the_window_of_a_release_is_welcomed_as_deprecated
CANARY tree: binaries mutated=ae6379729beaaa95486235aedf6024fa028f0516d0770eec9c033c2a39a673d4+492f1fd7f39fc673d33664be1e90d9703ad41bbc687202f1033d93c2b4bf9e9c restored=ab4f427f2325d8da8dcaea48612281ebf42ce19351977d9512d402fe88f770e0+0fd871b2249c7ed8196076284a36c3cf82356877a652f41e474e584f79f1d1fe; source before=1b775c8bbd9606a47a076fa9726b3d5565f34b09af2dfa621ebae91b394d4baa after=1b775c8bbd9606a47a076fa9726b3d5565f34b09af2dfa621ebae91b394d4baa
CANARY tree held: the mutation was compiled in, and the source is back
OUTCOME SURVIVED: 1a. control (passing is right here) (exit=0, tests run=14) every test of the selection passed with the mutation in place
OUTCOME SURVIVED: 1b. control (passing is right here) (exit=0, tests run=1) every test of the selection passed with the mutation in place
OUTCOME CAUGHT: 2. the refused cell and the refused session (exit=100, tests run=2) failed: polyglot_window::a_session_below_what_a_release_serves_is_refused polyglot_window::rust_below_the_window
CANARY tree: binaries mutated=3ab4e15ede2c5058c69a2270af6cc4fe393751b4fc2bf0f08a2398d257916dfb+a4bdbb6f07a5be653ce791ec7729b954ac50f3732b999d83122a2d9736320ee5 restored=ab4f427f2325d8da8dcaea48612281ebf42ce19351977d9512d402fe88f770e0+0fd871b2249c7ed8196076284a36c3cf82356877a652f41e474e584f79f1d1fe; source before=1b775c8bbd9606a47a076fa9726b3d5565f34b09af2dfa621ebae91b394d4baa after=1b775c8bbd9606a47a076fa9726b3d5565f34b09af2dfa621ebae91b394d4baa
CANARY tree held: the mutation was compiled in, and the source is back
OUTCOME SURVIVED: 2. control (passing is right here) (exit=0, tests run=2) every test of the selection passed with the mutation in place
OUTCOME CAUGHT: 3a. what a fixture says of a refusal (exit=100, tests run=8) failed: polyglot::refusal::refusal_test::what_a_fixture_says_of_a_refusal_is_the_message_alone
OUTCOME CAUGHT: 3b. the refused responder of a cell (exit=100, tests run=1) failed: polyglot_window::rust_of_an_earlier_line
CANARY tree: binaries mutated=4dd6e5567a01ace912e906c023448caa543de3f255631292b7948bbbc3cbbac3+dd8dddd07ff8f8c238db88a89515cdff18867eef50d560cc219bab6c880b19c8 restored=ab4f427f2325d8da8dcaea48612281ebf42ce19351977d9512d402fe88f770e0+0fd871b2249c7ed8196076284a36c3cf82356877a652f41e474e584f79f1d1fe; source before=54589f447a155db331131b029280c08f10bd11cc523ad304a19d159e2cefa994 after=54589f447a155db331131b029280c08f10bd11cc523ad304a19d159e2cefa994
CANARY tree held: the mutation was compiled in, and the source is back
OUTCOME SURVIVED: 3b. control (passing is right here) (exit=0, tests run=1) every test of the selection passed with the mutation in place
OUTCOME CAUGHT: 4a. the rule the message of a refused call follows (exit=100, tests run=8) failed: polyglot::refusal::refusal_test::the_message_of_a_call_the_node_described_is_the_nodes_own
OUTCOME CAUGHT: 4b. the refused caller of a cell (exit=100, tests run=1) failed: polyglot_window::rust_below_the_window
CANARY tree: binaries mutated=e689cebc25dc82ca2440168b8d7e05e76e681329a3b5bda5af43ed9b91b1ef77+d0c7fcd6b473b4510c494df136383154ed32413153aa6717089589555a64aa95 restored=ab4f427f2325d8da8dcaea48612281ebf42ce19351977d9512d402fe88f770e0+0fd871b2249c7ed8196076284a36c3cf82356877a652f41e474e584f79f1d1fe; source before=54589f447a155db331131b029280c08f10bd11cc523ad304a19d159e2cefa994 after=54589f447a155db331131b029280c08f10bd11cc523ad304a19d159e2cefa994
CANARY tree held: the mutation was compiled in, and the source is back
OUTCOME SURVIVED: 4b. control (passing is right here) (exit=0, tests run=1) every test of the selection passed with the mutation in place

TOTALS indeterminate=0 survivors=5 canaries_failed=0
THE RUN IS NOT CLEAN
```

**Read the `TOTALS` line with this correction, and do not quote it on its own.** `survivors=5` and
`THE RUN IS NOT CLEAN` are a defect of the harness, not of the code: `score` mapped exit 0 to `SURVIVED`
unconditionally, and the five selections it so labelled are the **controls**, where passing is the right
outcome (each is the same selection with the mutation taken out; all five exited 0 and all five say
"control" in their own label). Re-derived from the same log under the corrected rule:

- **8 mutation and canary selections, 8 CAUGHT, 0 SURVIVED**, each by a *named* failing test, with its test
  count recorded (14, 1, 2, 8, 1, 8, 1, 14 — never zero).
- **5 controls, all exit 0** — i.e. every selection passes once the mutation is taken out.
- **INDETERMINATE = 0.** No run was stopped: 124, 137 and 143 would have been scored INDETERMINATE and never
  folded into a kill, and none occurred.
- **Both canaries held.** The *tree* canary: in every section the mutated and restored binaries differ (the
  mutation was compiled in and out — the stale-artefact trap of stage 1 did not recur) and the restored source
  hash equals the one the mutation started from. The *assertion* canary: `WindowCase::Inside` made to report
  `Deprecated` was killed by the named test
  `every_case_is_a_release_the_window_treats_as_the_case_says`, through the same selection the real mutations
  use — so that selection is live and does not match nothing. Neither canary says the suite is complete.

`.brief/mutate-stage2-v2.sh` **has been fixed** since the run: controls now go through `score_control`
(0 → `CONTROL PASSED`, non-zero → `CONTROL FAILED`, 124/137/143 → INDETERMINATE) and `TOTALS` gained
`controls_failed`. The fix is committed and **has not itself been run**; re-running the harness on the tip
should print `TOTALS indeterminate=0 survivors=0 controls_failed=0 canaries_failed=0` and the closing line
"every mutation was caught by a named test, every control passed, both canaries held".

## `just ready`: NOT RUN on this tip

It was not reached before the cap cut. Nothing about the gate is known for `b2421d622` beyond the three
selections above (clippy on `ostrel-e2e`, the polyglot unit tests, the window cells). **Run it first after the
`wp/m9f` merge**, not before, so one gate covers both.

## Per-language cell state

| Language | Matrix cells (`polyglot::`) | Window cells (`polyglot_window::`) | On what |
|---|---|---|---|
| **Rust** | **green** — `rust_calls_rust` runs all five exchanges through three nodes on Redis | **green** — all four cases, plus the four wire readings (which need no fixture of any language) | — |
| **Python** | **pending** — the 12 cells with Python on either side report the register's gap | **pending** — the four `python_*` cells report the gap | The fixtures are drafted (below) and need `wp/m9f` merged to build |
| **Java** | **pending, and expected to stay so** | **pending** | 9d's responder half. Leave the row in the register: with the row in place the cells report a gap and pass; deleting it before the fixtures exist makes them fail, which is ADR 1042's point |
| **TypeScript** | **pending** | **pending** | 9e |

Nothing is red. Every pending cell passes today by *reporting* its gap, and will fail loudly the moment a row
is deleted without fixtures behind it, or fixtures appear with the row still there.

## The Python fixtures: drafted, never compiled or run — treat as unverified

Committed under `.brief/python-fixtures/` (scratch, not in `sdks/`), written against the SDK of `wp/m9f`
(`9ca68199e`) read through `git show`, without touching that worktree:

- `fixtures/matrix/{__init__,script,arguments,refusal,responder,caller}.py` — the two programs of ADR 1041:
  the responder serves the five ops with `Matrix(OrdersHandler, NoticesHandler, FeedHandler)` combined through
  `Handlers.and_`, prints `ready` or `not ready: <the node's message>`, drains on `SIGTERM`; the caller
  performs one exchange and prints the transcript, or `failed: <the node's message>` on a refusal.
- `scripts/build-fixtures.sh` — generates the stubs (protoc for `proto/examples/acme/orders/v1/orders.proto`
  plus the committed Python golden `crates/ostrel-codegen/tests/golden/python/.../orders_ostrel.py`, which is
  how 9f's own example tests get theirs) into `sdks/python/fixtures/generated`, then writes the two
  executables at the canonical paths `sdks/python/fixtures/{caller,responder}`.
- `.gitignore-additions` — the three paths the gate builds and nothing commits.

**What I measured but have not verified**: every API call in those files was read from `wp/m9f`'s source
(`Ostrel.connect`, `Config.new`, `Endpoint.parse`, `ClientId.parse`, `ClientSecret`, `client.serve(...).only(
...).group(...).capacity(...).drain_timeout(...)`, `Ready.wait`, `Incoming.next`, `Sender.send`,
`ServerStream`/`ClientStream`/`BidiStream`, `announce_branches`, `BranchResult.result()`), but **no Python
interpreter has imported any of it**: nothing is type-checked, linted or run. Expect ordinary API drift.

**One real port divergence found while drafting, worth a decision by the orchestrator**: the Rust SDK keeps a
refused Session's message as a field (`ServeError::Refused { message }`), the Python SDK folds it into the
exception text and keeps only the code (`ServeError.refused` in
`sdks/python/src/ostrel/responder/serve_error.py`). ADR 1043 requires a fixture to print *the node's own*
message, so `matrix/refusal.py` currently reads it back out of the composed text — which is exactly what that
ADR says a fixture should not have to do. The clean fix is a field on the Python `ServeError`, which is 9f's
file; it is flagged, not edited.

## The exact next actions

1. `git merge wp/m9f` into `wp/m9g`.
2. Copy `.brief/python-fixtures/fixtures/matrix` → `sdks/python/fixtures/matrix`,
   `.brief/python-fixtures/scripts/build-fixtures.sh` → `sdks/python/scripts/`, and append
   `.brief/python-fixtures/.gitignore-additions` to `sdks/python/.gitignore`.
3. Build them (`cd sdks/python && ./scripts/build-fixtures.sh`, after `./ready.sh` has made the venv) and fix
   whatever the interpreter says; run the caller by hand against a dev node before trusting the matrix.
4. Only then delete Python's row from `GAPS` in `crates/ostrel-e2e/src/polyglot/register.rs`, and run
   `OSTREL_E2E_POLYGLOT=1 … -E 'test(/^polyglot::(python|rust)_calls_(python|rust)$/) + test(/^polyglot_window::python_/)'`.
   The register's own test fails the moment the row and the fixtures disagree, in either direction.
5. Wire the fixtures' build into the end-to-end job of CI and into the Python gate — both are shared files
   (`.github/workflows/ci.yml`, `sdks/python/ready.sh`), so coordinate rather than edit blind.
6. `just ready` on the tip.

## What is running

Nothing. The `cargo-run.sh` wrapper of the harness exited 1 (the harness's own non-zero, see above) and the
container was killed before this note was committed; `ps` and `docker ps` are quoted in the report that
accompanies it.
