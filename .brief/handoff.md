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

**Both are green**, run as `.brief/gate-tip.sh`, whole output kept in `.brief/gate-tip.txt` (23338 lines):

```
=== just ready exit=0
=== just ready-python exit=0
=== GATE rust=0 python=0
WRAPPER EXIT=0
```

This is the gate of the package: the Rust gate and the gate of the Python SDK, on the tree that holds both
branches. The wheel proof above the Python line shows its two tampered cases failing and naming `Sender`,
so that check ran rather than passing vacuously.

An earlier `just ready` on the pre-merge tip was killed deliberately (exit 137, `.brief/ready-tip.txt`)
because the merge superseded it. Under this package's own rule a 124, 137 or 143 is INDETERMINATE and never a
result, so that run says nothing and is kept only to explain the file.

The gate ran on `48f3601e1`. The commits after it change `.github/workflows/ci.yml` and this note, neither of
which any step of either gate reads; the workflow was checked separately, below.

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

- **ADR 1041's "drains and exits on `SIGTERM`" is unproven for the Python fixture, anywhere.** This is an
  owed item for assembly, not merely a hole in the matrix, and it was checked rather than assumed:
  - No matrix cell can prove it: a cell drops its `ResponderProcess`, which kills (`kill_on_drop`), and only
    a scenario calling `terminate()` sends `SIGTERM` — no polyglot cell does.
  - The **drain the fixture delegates to is proven** in the Python suite: `Serve.run_until(shutdown)` ending
    in a Drain and a Drained is asserted in `sdks/python/tests/test_public_surface.py:112`-`128`
    (`stop.set()` → `await node.next_of("drain")` → `node.send(s.drained())`), and
    `sdks/python/tests/support/serving.py:79` drives the same path for many more tests.
  - A **signal becoming that shutdown** is proven only for `ostrel.sync`:
    `sdks/python/tests/test_sync.py:413` (stopped from another thread) and `:429` (`SIGINT` →
    `KeyboardInterrupt` → drains first). That is the surface 9f recorded as untried against a real node.
  - So `SIGTERM` itself, and the async fixture's own `loop.add_signal_handler(signal.SIGTERM, stop)` wiring,
    is exercised by nothing in this repository. The Rust equivalent is covered by `responder_drain.rs`.
- **The fixtures have no unit tests of their own.** Their tests are the cells, and the mutation run above is
  the evidence that the cells kill defects in them.
- Neither `ostrel.sync` nor the conformance driver is on the fixtures' path: they use the asynchronous
  surface only. So nothing here rests on what 9f flagged as untried against a real node.
- **`protoc` in CI is now pinned by checksum, in both jobs that need it.** `ready-python` had none at all
  while `ready.sh` requires exactly 28.3, so that job failed before this merge; and the end-to-end job asked
  `taiki-e/install-action` for `protoc`, whose manifest tracks protobuf's older `3.x` numbering (its `latest`
  is `3.37.0`, pointing at release v37.1) and cannot name 28.3 at all — so the installer could not be
  mirrored, and a protoc of another line would also have risked a gencode-against-runtime mismatch in the
  generated messages. Both jobs now install the pinned release by `curl` and `sha256sum --check`, which is
  what this workflow already does for kind and kubectl, with the version and digest in the workflow's `env`.
  The commands were run for real in the dev container: the digest matches and the installed binary reports
  `libprotoc 28.3` (`.brief/verify-ci-protoc.txt`). **Neither step has ever run on GitHub.**

## Two notes for the pull request, in their own right

### The generated messages are built against a pinned compiler, and that is a correctness matter

The Python fixtures import messages that `protoc` writes for `acme.orders.v1`, and the package's own wire
modules are committed as the output of **protoc 28.3** — `sdks/python/scripts/generate-wire.sh --check`
refuses to differ from that version by name. A job that installed a protoc of another line would have
generated the fixtures' messages with a different compiler than the one everything else is held to, and
protobuf's generated code carries a runtime-version check: gencode from a much later compiler asks for a
runtime newer than the SDK's `protobuf>=5.28.3,<8` can resolve, and it fails at import, months later and far
from the cause. That is why `protoc` is pinned by version *and* digest rather than merely installed, and why
the pin lives once in the workflow's `env`. The archive must also be the one that carries
`include/google/protobuf/`: `proto/ostrel/options.proto` imports `descriptor.proto`, so a lean build of
protoc cannot compile the contract at all.

### A process finding, for the way the next package reads a working step

"Mirror the step that works" is only safe once the working step has been checked to work *for the reason it is
assumed to work*. The end-to-end job asked `taiki-e/install-action` for `protoc` and passed every local run —
because the dev container already has 28.3 on its PATH, not because the action installed it. The action's
manifest tracks protobuf's older `3.x` numbering and would have installed 37.x on a runner. Being told to copy
that step is what caused it to be read.

## The remaining work of 9g

1. **Owed to assembly, not done here**: ADR 1041's "drains and exits on `SIGTERM`" is unproven in Python end
   to end — and what is unproven is `SIGTERM` *on the async surface*, the one the fixtures and real
   deployments use, since the only signal-to-shutdown test is `ostrel.sync`'s `SIGINT`. No matrix cell can
   reach it by construction (`kill_on_drop`, never `terminate()`). The delegate path is proven at
   `sdks/python/tests/test_public_surface.py:112`-`128`, and the Rust equivalent by `responder_drain.rs`. If
   assembly has no slot for the test, the pull request says this plainly rather than letting a shipped ADR
   requirement look verified.
2. **Done.** The corrected stage-2 scorer (`score_control`, `controls_failed` in
   `.brief/mutate-stage2-v2.sh`) has had its green pass on the merged tip. Raw log
   `.brief/mutation-stage2-v2.txt`, which now holds this run rather than the one scored by the defective
   rule. Verbatim:

   ```
   TOTALS indeterminate=0 survivors=0 controls_failed=0 canaries_failed=0
   every mutation was caught by a named test, every control passed, both canaries held
   ```

   Eight mutation and canary selections, eight CAUGHT by a named failing test (14, 14, 1, 2, 8, 1, 8, 1 tests
   run — never zero), five controls all `CONTROL PASSED` where the earlier rule had called them survivors,
   nothing INDETERMINATE. Both canaries held: the *tree* canary shows mutated and restored binaries differing
   in every section with the source hash back where it started, and the *behaviour* canary shows a deliberate
   break of `WindowCase::Inside` killed by the named
   `every_case_is_a_release_the_window_treats_as_the_case_says` through the same selection the real mutations
   use. Neither canary says the suite is complete.
3. Java and TypeScript cells, when 9d and 9e land: delete the row, add the line to `just polyglot-fixtures`,
   build the two executables. Nothing else.
4. The acceptance table of `docs/milestones/M9.md` — clause 1 needs all four languages, so its row stays
   open; the 9g row of the milestone table likewise.
