# 9f Python SDK: handoff (provisional, finalised at park)

Branch `wp/m9f`, worktree `/Users/naharoo/Projects/octobi/ostrel-wt/m9f`. Never push, switch branches or rebase.
Tip before the wip commit of this note: `2e979299f`. The tip after is `git log -1`.

## Merged into wp/m9f
- Caller, `Ostrel.connect`, never-written proof, resubmission rule, reattach/detach fixes.
- Testkit (`389e3044`, helper tip `bc45075e9`), CI job and recipe `example-tests-python`.
- Streams (`cdbaac39`, `4c88b7b5`, `2e979299`; helper tip `e55d49008`).
- Driver: caller and streams commands. Caller sweep 70 of 72; the two failing scenarios are the trace-context ones.
- ADRs 0980-0983, 0988-0990 indexed. 0991 (ClientStream.completion repeats) written and indexed in the wip commit.

## Not merged, where it is
- `wp/m9f-responder`, worktree `ostrel-wt/m9f-responder`, tip `e14968572` (tests for baggage and tracestate, red,
  green patch `propagation_green.py` NOT applied, kept in the approved temp dir). Earlier: `1afc92df4` ADRs 0984-0987,
  `6ac176f0a` stage-5 drafts (unrun), `659296c36` stage 4. Uncommitted there: `.brief/` only (ignored).
- Stage 5 (session, serve, ready, serve_error) is committed but never run green.
- `m9f-sweep4` (detached at `659296c36`): throwaway sweep tree, clean.

## Exact next action
1. Resume the responder helper (`ses_d7094fcafffelbAVk4vHEKJYwO`): read `m9f-prop-red3.log` (red must name real cases,
   not collection errors), apply the green `propagation.py`, `just ready-python`-level gate on its branch, commit green.
2. Clean stage-4 and stage-2 re-run with the new `sweep.py` (INDETERMINATE, no asserts, two canaries) on
   `m9f-sweep4`, raw output to a named file. Both `stage N exit:` lines are the completion test, not `finished`.
3. Merge `wp/m9f-responder` into `wp/m9f`; I own conflicts in `pyproject.toml`, `__init__.py`, `client.py`, ADR index.
4. Run `.brief/mut_completion.py` in the container (not yet run) and require: baseline exit 0, mutant exit non-zero
   with `FAILED ...can_be_awaited_more_than_once`, `restored`.

## Outstanding
- `ostrel.sync`; extend `test_golden.py` and `scripts/check-wheel.sh` to use the surface after import (the wheel proof
  is complete only then); the surface ADR (0992+, includes options_pb2 packaging rule, keepalive in the caller, wheel
  proof limit).
- ADR 0987 corrected: each tracestate/baggage divergence named per case (parse per the definitive rules relayed by the
  user; storage = parsed ordered pairs plus wire text; OTel `TraceState` cannot hold duplicates, empty key, keys
  differing by trailing whitespace, non-ASCII values; baggage created locally or with a changed value carries no
  properties). Each with a test asserting the divergent behaviour; one line for the PR.
- Driver: responder commands, `trace` injection; sweep until 125 scenarios pass; `just sdk-conformance python` green.
- Name-by-name table of the 64 stage-4 entries (62 room given to each attempt, 63 stop keeps the items held, 64
  violation does not end the items replace the original room overrun and violation read every time; stage 2's 66 is its
  own list). The responder helper owes it.
- Parity checks: UNEXPECTED_FRAME vs BEFORE_ACCEPTED vs Rust.
- `just ready-python` on the final tip, captured raw to a file.
- `ClientStream.completion()` repeats: decided KEEP and declared (ADR 0991, test
  `test_the_response_of_a_stream_request_can_be_awaited_more_than_once`). Rust consumes once by ownership (move), so
  there is no Rust runtime error to match; a raise would also break retry after `wait_for`. Mutation proof pending.

## Not verified
Released-image path `ghcr.io/naharoo/ostrel:<version>`; `just dist` / `just image` inside `example-tests.sh`;
real-node runs used a sibling debug binary (`--data-bind`); CI job never run on GitHub; no run against a real gateway
for streams; framing and token fakes not audited against spec text; the driver has no unit tests.

## Dependencies and licences (for conscious approval)
New: `cryptography`, `opentelemetry-api`, `testcontainers` (testkit extra). Allow list: `MIT-0`,
`Apache-2.0 OR BSD-3-Clause`, `PSF-2.0` (`typing_extensions` via `opentelemetry-api`). `deny.toml` not touched.

## Standing rules for the report
Capture raw, filter at read time. Isolate by checking out what you measure, never by subtracting. A hang is
INDETERMINATE, never a kill. Where git holds the pristine state, compare against git. Where a port cannot reproduce
Rust, declare and test the divergence.

## Results read at park
- ADR 0991 mutation: baseline exit 0, mutant exit 1 killed by
  `FAILED tests/test_streaming_client.py::test_the_response_of_a_stream_request_can_be_awaited_more_than_once`,
  file restored. Log: `T/opencode/m9f-completion-mut.log`. The test is therefore proven, not just committed.
  (T = /private/var/folders/x_/2_dp5k0j7rv7rw1xf7rzn7wh0000gn/T)
- Responder trace tests, red on the unchanged source (`T/opencode/m9f-prop-red3.log`): 26 failed, 61 passed, every
  failure an assertion on a named case (32-piece cap, empty pieces, `a==b`, `=1`, duplicates, 14-byte vendor part,
  baggage properties), no collection error. The green patch is committed on wp/m9f-responder as a wip commit, unrun.
- NEW `.brief/sweep.py` self-test FAILED (`T/opencode/m9f-selftest.log`, `sweep exit: 1`). The three assertion-canary
  cases behaved as intended (valid exits 0; wrong test name aborts; unpinned boundary aborts), and `PYTHONOPTIMIZE=1`
  is refused. BUT the control (a mutant the tests kill) must exit 0 and exited 1, and the cases for a hang, a surviving
  mutant and a digest change show only `exit 1` with no marker line. So the new sweep.py is NOT yet trusted: find
  out why the control exits 1 before any sweep with it counts. The clean stage-4/stage-2 re-run has NOT been done.
  Only the old-harness run (64 and 66 entries, 0 survivors, no INDETERMINATE possible) exists, and it is not clean.

## Green run of the responder tree (helper's gate, read from its raw shell output)
On wp/m9f-responder with the green propagation.py and the stage-5 drafts: 17 failed, 1229 passed in 213 s. NOT green.
- 1 propagation test still fails: test_the_thirty_two_are_pieces_and_empty_ones_count_before_they_are_skipped.
- 10 in test_responder_serve.py and 6 in test_responder_session.py (stage-5 drafts, first time they ran).
- ruff: 35 errors (unused noqa SLF001, E501, F401, S105, A001). mypy: 17 errors in 5 files. Coverage 98% total, but
  session.py 83%, serve.py 89%, ready.py 93%, serve_error.py 96%; the gate needs 100% per file.
- The job also ran `ruff format` in the tree, so the tree changed; all of it is committed as 2646b42f8 (wip, not green).
- That helper log is tail/grep-filtered at capture. The unfiltered rerun is `T/opencode/m9f-prop-green-raw.log`
  (started by me on the committed tree; it may have started while the helper's job was still rewriting files, so
  read it knowing the first minutes may be a mixed tree). It was still running when this was written.

## Why the park claim was wrong
I checked with `ps aux | grep` and `docker ps` and both were empty at that moment. But the responder helper's SESSION
was live and launched a new job after my check (ps cannot see an agent that is idle but able to start work). I also
only killed the cargo-run.sh wrapper, not its container, so the container finished and wrote its log anyway. The
helper is now told to stop and replied "stopped". Rule for next time: stop agents first, then kill the container
(`docker kill`), then check ps/docker ps and quote them.

## Running state at park
One job of 9f is running on purpose: my raw gate rerun (`cargo-run.sh m9f-responder 1500`, container
`ostrel-build-m9f-responder-34404`). It only reads the tree. Everything else is stopped; the helper session is idle.
Worktrees: m9f (this note's commit), m9f-responder `2646b42f8` (wip, not green), m9f-sweep4 `659296c36` (detached),
m9f-streams `e55d49008`, m9f-testkit `bc45075e9`. Other packages' jobs were left alone.
