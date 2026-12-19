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

## Running state
Provisional. At park, this section says what was killed. Queued when written: my `cargo-run.sh m9f` completion
mutation run and the responder's red run, both waiting on slots behind other worktrees.
