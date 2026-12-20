# 9g handoff — the Python cells are live; 9f is merged in

The next session needs nothing from the conversation this was written in.

## The branch

- Tip: see `git log --oneline -1`. The commits of this stage, oldest first:
  - `fabcc6e95` the Python SDK plays the matrix and the window, and its row leaves the register
  - `1cbac9830` the Python cells are proven able to fail, by four mutations
  - `97d83b990` **Merge the Python SDK (wp/m9f) into wp/m9g**
  - `48f3601e1` the matrix fixtures are read by the gate of the SDK they are written against
- **`wp/m9` is merged in** at `7100634af`. **`wp/m9f` is merged in** at `97d83b990`, bringing `6ea0c20a4`.
  One conflict, in the scratch note `.brief/handoff.md`, which both branches wrote: this note is the resolved
  one and 9f's is kept beside it as `.brief/handoff-9f.md`. Everything else merged on its own — `ci.yml`,
  `justfile`, `docs/adr/README.md` among them. Raw output in `.brief/merge.txt`.
- `stash@{0}` holds the copy of 9f's tree that was materialised in this worktree by hand before the merge,
  stashed rather than deleted so nothing was destroyed. **It can be dropped**: every file in it was proven
  byte-identical to `6ea0c20a4`, which the merge brought in. One thing was recovered from it — the line
  rewrap of the fixtures, which had been made after their commit.

## What is green, and what proves it

- `OSTREL_E2E_POLYGLOT=1 cargo nextest run -p ostrel-e2e --all-features --locked -E 'test(/^polyglot_window::/) + test(/polyglot::/)'`
  → **144 tests run: 144 passed**. Among them the cells that were pending until this stage:
  `polyglot::python_calls_python`, `polyglot::python_calls_rust`, `polyglot::rust_calls_python`, and
  `polyglot_window::python_{inside_the_window,deprecated,below_the_window,of_an_earlier_line}`.
- A matrix cell runs **all five exchanges** (request-response, request-stream, stream-request, channel,
  Broadcast) through **three nodes on Redis**, with a responder fixture in each of two groups, so a Python
  Broadcast really answers on two branches. A window cell asserts the node's own
  `/api/v1/registrations` reads `ostrel-python/<the stamp>`.
- `ruff format`, `ruff check`, `mypy --strict` over the fixtures: clean (195 source files), `.brief/lint5.txt`.

### The cells are proven able to fail

`.brief/mutate-python.sh`, raw log `.brief/mutation-python.txt` (committed whole, so the numbers can be
re-derived). Four mutations, each answered by a control run of the same selection with the mutation taken out:

```
OUTCOME CONTROL PASSED: 0. preflight, nothing mutated (exit=0, tests run=8) the selection passes with the mutation taken out
OUTCOME CAUGHT: 1. the answer of the Python responder carries no sdk name (exit=100, tests run=8) failed: polyglot::python_calls_python polyglot::rust_calls_python polyglot_window::python_deprecated polyglot_window::python_inside_the_window
OUTCOME CONTROL PASSED: 1. control (exit=0, tests run=8) the selection passes with the mutation taken out
OUTCOME CAUGHT: 2. a refused Python responder prints its SDK's prose (exit=100, tests run=8) failed: polyglot_window::python_below_the_window polyglot_window::python_of_an_earlier_line
OUTCOME CONTROL PASSED: 2. control (exit=0, tests run=8) the selection passes with the mutation taken out
OUTCOME CAUGHT: 4. the Python caller prints a transcript of its own (exit=100, tests run=8) failed: polyglot::python_calls_python polyglot::python_calls_rust polyglot_window::python_deprecated polyglot_window::python_inside_the_window
OUTCOME CONTROL PASSED: 4. control (exit=0, tests run=8) the selection passes with the mutation taken out
OUTCOME CAUGHT: 3. the Python responder fixture is not built (exit=100, tests run=8) failed: polyglot::python_calls_python polyglot::rust_calls_python polyglot_window::python_below_the_window polyglot_window::python_deprecated polyglot_window::python_inside_the_window polyglot_window::python_of_an_earlier_line
OUTCOME CONTROL PASSED: 3. control (exit=0, tests run=8) the selection passes with the mutation taken out
CANARY tree: sources before=0fb506f5ae84648c4e7081abd81929c7d51b6910b2a1f11b5b5ff908dbc6f4a9 after=0fb506f5ae84648c4e7081abd81929c7d51b6910b2a1f11b5b5ff908dbc6f4a9
CANARY tree held: the fixtures are back as they were
TOTALS indeterminate=0 survivors=0 controls_failed=0
every mutation was caught by a named test, every control passed, the tree is back
```

**Which cells each mutation kills is the evidence that matters.** A mutation of the Python *responder* kills
`rust_calls_python` and leaves `python_calls_rust` passing; the *caller* mutation kills the reverse. The cells
test the direction they name, rather than passing along one shared path. What the canary does **not**
establish: that the fixtures cover anything beyond what these four mutations touch, or that the suite is
complete.

## `just ready` and `just ready-python` on the merged tip

Run as `.brief/gate-tip.sh` in the slot, output `.brief/gate-tip.txt`. **If that file ends in
`=== GATE rust=0 python=0` the gate is green on this tip**; `WRAPPER EXIT=124/137/143` means the container was
stopped and the gate says nothing at all — rerun it rather than reading the partial log. An earlier `just
ready` on the pre-merge tip was killed deliberately (exit 137, `.brief/ready-tip.txt`) because the merge
superseded it; it is not a result.

## Per-language cell state

| Language | Matrix (`polyglot::`) | Window (`polyglot_window::`) | On what |
|---|---|---|---|
| **Rust** | green | green, plus the four wire readings | — |
| **Python** | **green** | **green** | — |
| **Java** | pending | pending | 9d's responder half. Its row stays in the register, so the cells report the gap and pass; the row's own test reads the repository, so the row cannot outlive the fixtures |
| **TypeScript** | pending | pending | 9e, likewise |

No `python_*` cell passes by reporting a gap any more; the register has no Python row.

## Files 9f owns that this package touched, and why

All three for one reason: the fixtures import modules that are generated, and their types cannot be read
without them.

- `sdks/python/pyproject.toml` — `fixtures/matrix` under mypy, `fixtures/generated` on `mypy_path`, and the
  generated messages judged as leniently as the package's own wire modules (the pattern already there for
  `ostrel.gateway.*`). `fixtures` added to ruff's `src` so `matrix` resolves as first-party.
- `sdks/python/ready.sh` — builds the fixtures before the checks. It costs the gate nothing it did not
  already need: it already requires `protoc` 28.3 for `generate-wire.sh --check`.
- `sdks/python/scripts/build-fixtures.sh` — this package's own file, but it lives among 9f's scripts.

## What is deliberately not done, and what is not covered

- **The drain on `SIGTERM` is not exercised by any cell.** A matrix cell drops its `ResponderProcess`, which
  kills (`kill_on_drop`); only a scenario that calls `terminate()` sends `SIGTERM`, and none of the polyglot
  cells do. The Python responder implements the drain ADR 1041 asks for, and nothing here proves it works.
  The equivalent for the Rust SDK is proven by `responder_drain.rs`; the Python equivalent belongs to the
  SDK's own gate, not to the matrix.
- **The fixtures have no unit tests of their own.** Their tests are the cells, and the mutation run above is
  the evidence that the cells kill defects in them.
- Neither `ostrel.sync` nor the conformance driver is on the fixtures' path: they use the asynchronous
  surface only. So nothing here rests on what 9f flagged as untried against a real node.
- **`ready-python` in CI has no `protoc`**, while `ready.sh` requires 28.3 and exits 1 without it. That is a
  gap in 9f's own job, present on `wp/m9f` before this merge, and not edited here because pinning a version
  through `taiki-e/install-action` cannot be verified from this machine. The e2e job, which this package does
  own, installs `protoc` and Python and runs `just polyglot-fixtures` before `just e2e`.

## The remaining work of 9g

1. The corrected stage-2 scorer (`score_control`, `controls_failed` in `.brief/mutate-stage2-v2.sh`) is still
   committed **unrun**. Running it should print
   `TOTALS indeterminate=0 survivors=0 controls_failed=0 canaries_failed=0`.
2. Java and TypeScript cells, when 9d and 9e land: delete the row, add the line to `just polyglot-fixtures`,
   build the two executables. Nothing else.
3. The acceptance table of `docs/milestones/M9.md` — clause 1 needs all four languages, so its row stays
   open; the 9g row of the milestone table likewise.
