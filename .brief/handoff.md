# 9e handoff (parked 2026-12-20, by the orchestrator)

Branch `wp/m9e`, worktree `/Users/naharoo/Projects/octobi/ostrel-wt/m9e`. Nothing of mine is running. The one live process is the helper's sweep, pid 18206 (below), left on purpose.

## Tip and what is committed

- Tip before this note: `a3dde526f` (the red set below). This note is committed on top of it.
- Merged: caller half, testkit (`eb00ca014`), streams (`05dde7ca0`), responder (`475a93e0d`). Full suite after the responder merge: 75 files, 1620 tests, green (filtered capture, so read it as "no failure line seen", not as a raw result).
- `a3dde526f`: RED set in `sdks/ts/packages/sdk/src/propagation.test.ts` (see hook-red3 below). Deliberately red; no code for it yet.
- Not yet merged from `wp/m9`: tip `d6377d63` (known conflicts: `docs/adr/README.md`, `sdks/ts/.gitignore`; keep both sides).

## Uncommitted, and where

- `m9e-responder` worktree (`/Users/naharoo/Projects/octobi/ostrel-wt/m9e-responder`, branch `wp/m9e-responder`, tip `dccca1f4c`): modified `sdks/ts/packages/sdk/src/responder/trace-header.test.ts` and `trace.test.ts` (tracestate cases from the opentelemetry 0.33.1 source, the `receivedBaggageText` round-trip cases, split blank-character fixtures). These are NOT in `m9e`. The corrected fixtures have never run. Scratch: `.scratch/` in that worktree.
- `m9e` itself: clean apart from this note.
- `m9e-streams` worktree: clean; only untracked scratch `mut.sh`, `mut2.sh`, `spike`.
- Outside the repo, kept on purpose: `ostrel-wt/M9E-HARNESS-PROPOSAL.md` (option B, already routed by the user; needs nothing more).

## The live job: pid 18206 (the only thing running)

- `cargo-run.sh m9e-responder 900 ...`, started 03:03:31, queued behind the two shared slots. It had no container when I parked; `BASE` is UNKNOWN.
- Log: `/Users/naharoo/Projects/octobi/ostrel-wt/m9e-responder/sdks/ts/.scratch/sweep.log`. A copy to `/private/var/folders/x_/2_dp5k0j7rv7rw1xf7rzn7wh0000gn/T/opencode/sweep.log` was only made by watchers that I killed, so make it yourself once the log has `END`.
- Markers printed into it: `BASE-START`, `TRIM-START`, `LENGTH-START`, `END`.
- Reading order, before anything else:
  1. No log, empty log, or no `BASE-START`: it never got a slot. Re-arm a watcher on pid 18206 plus the `END` marker in that file (never `pgrep -f` on a worktree name) and wait. Do NOT queue a second sweep.
  2. `BASE-START` but no `END`: it started and died. That is a finding, not queue weather. Report it.
  3. With `END`: read `BASE` first. If `BASE` is red, STOP: that is the red run for the corrected fixtures (record the failing case names), not a sweep result. Fix what is wrong (the fixture if the Rust source says so; otherwise the parser), then requeue one sweep against a green `BASE`.
  4. If `BASE` is green, the parser already implements the rules and the cases are characterisation tests whose value is the mutants.
- Predicted kill sets, written before the run (judge by case NAME, not totals; a smaller or different set is itself a signal):
  - `TRIM` (piece trim -> JS `.trim()`): 12 cases. Six blanks BEFORE the member that should make the state empty but now parse: U+00A0, U+2003, `\v`, `\f`, `\r`, `\n`. Six blanks AFTER the member that differ in `serialize()` (JS trim strips them off the value; Rust keeps them, since `valid_value` has no charset check): the same six.
  - `LENGTH` (`Buffer.byteLength(value)` -> `value.length`): exactly 2 value cases: `é` x256 (512 bytes, 256 units) and `é` x128 + `a` (257 bytes, 129 units). The 256-byte `é` x128 case is explicitly NOT on the list (256 either way). If only one fails, something is off.
- Restore check: `trace-header.ts` is clean at `HEAD` of `wp/m9e-responder`, so `git status --porcelain` on it printing nothing is valid, plus `cmp` against a `mktemp` copy.

## hook-red3 (read, raw file kept as `.../T/opencode/hook-red3.txt` and `hook-red3.final.txt`)

`propagation.test.ts`: 9 failed, 14 passed, 23 total. All nine are `AssertionError`; the log holds no `tsc` or eslint output (they print nothing when clean; vitest ran to its `Duration` line).
- The 13-key read-back PASSED: `@opentelemetry/api` 1.10.0 holds every key (space, `=`, `,`, `;`, tab, `é`, empty), so the filter has to be ours; in Rust the library refuses non-token keys.
- RED: the seven rejection cases (`bad key`, `bad=key`, `bad,key`, `bad;key`, tab, `é`, empty), each sent next to `good=1`; the all-refused-no-span case (sent `bad key=1`, wanted no trace); the received-text forwarding case (`b=2, a=1;p=x,k=%c3%a9` went out as `a=1;p=x,b=2,k=%C3%A9`).
- PASSED already, so characterisation and not red-first: the properties-per-member test and the add-a-member test (the helper's code already builds each entry with its own metadata; the properties test reads `a`'s and `b`'s metadata back before encoding), and the control (upper-case, leading `-`/`_`, `+` and punctuation keys are tokens and are sent).
- NOT verified: that each red case is red for exactly the reason in its commit message beyond reading its `Received` value. Mutation checks on the green wiring are not done.

## Remaining work, in order

1. Wiring in `sdks/ts/packages/sdk/src/propagation.ts`: `baggageOf` = `receivedBaggageText(active) ?? <encode the members>` (`receivedBaggageText(active: Context): string | undefined` is in `responder/trace.ts`, already merged); drop members whose key is no Rust token (`!#$%&'*+-.^_` + backtick + `|~` and alphanumerics; non-empty). All-refused with no span: no trace field at all. Then run the 9 red cases green, and mutation-check: forwarding, each key class, token control, properties-per-member (mutate to drop metadata on edit). Mutations only against a tree without the fix, per the milestone rule; pristine copies via `mktemp`.
2. Bring the helper's uncommitted tracestate/blank-fixture tests into `m9e` (merge `wp/m9e-responder` after the helper commits them). Read `sweep.log` first. Known fixture rules: a trailing blank stays in the value (`a=1\n` parses, exact `serialize()` string), a leading blank lands in the key and empties the state. Check the 32-piece cap counts empty pieces (source: `split_terminator(',').take(32)`).
3. Merge `wp/m9` (tip `d6377d63`); check the testkit's exact SDK version pin against `wp/m9` ADR 1023; wire the testkit streaming/responder seams and the driver's streaming, broadcast and responder commands (currently `unknown_command` / not built).
4. Add the public interruption field to `OstrelFailure` (red first) and remove `BroadcastRun.endedAs()` (ADR 1011).
5. One commit for the ~50-site `toMatchObject` -> `toEqual` pass, a mutation per shape; list surviving drift mutants by site; classify the remaining `stringContaining` uses (`ostrel.test.ts:261`, `wire/call-stream.test.ts:150`, `outcome.test.ts:221`).
6. `npx prettier --write`, eslint, then `just ready-ts` COLD on the tip.
7. The full 125 scenarios, run ONCE, raw to a file in the approved temp directory; accounting from that file only. The earlier "57 of 125, none unattributed" claim is withdrawn.
8. Final report with every item the brief lists (see the checkpoint), including instance fourteen in the user's words and the `U+FF5E` vs `U+1F600` sort fixture and the baggage key fixtures that discriminate.

## Things not written down anywhere else

- Own gaps: the frame-probe log was deleted by me (`.probe`), so Rust's abandon frames are "not distinguishable"; the TS tests pin only TS's frames (`call-stream.test.ts:227`, `:241`, `connection.test.ts:315`). Rule adopted: a probe directory is an artefact, nothing that produced a cited number is deleted. The harness proposal (B) will turn the Rust fact into a named red if Rust sends both frames.
- I did not run the streams helper's audit table (per-occurrence matcher table for the seven new test files), nor compare ADR 1012's capability lists to Rust again.
- Responder helper tests still owed: mutation checks for the Welcome bound, "no timer left behind" and the `no_token` path; ADRs 1014/1015; the byte-identical resend test; Rust-order sorting; `Ostrel.serve` and the `index.ts` exports; coalescing proof of Session-open; `surface_check`; the report tables; coverage. ADRs 1010-1012 are the streams helper's; 1013 Welcome bound; 1016 trace propagation.
- Declare-and-test rule (user, tonight): where a port cannot reproduce Rust the divergence is declared in an ADR, pinned by a test, and in the PR description. Asymmetry for the PR text: the OTel API in TS validates no baggage keys, so the token filter is ours, in Rust it is the library's.
- TraceState reading, for the other ports (relayed by the user): from opentelemetry 0.33.1 `TraceState::from_str`: `split_terminator(',').take(32)` counts empty pieces; trim is space and tab only; no `=` fails the whole string; key = before the first `=` (untrimmed), value = after it with all leading `=` stripped; key <= 256 bytes, `a-z0-9_-*/@`, first char `a-z0-9`, one `@`, vendor <= 13 bytes, char after `@` `a-z0-9`, empty key valid; value <= 256 bytes, no `,` or `=` (the comma rule is unreachable through `from_str`); duplicates kept.
- Rust bugs found, not fixed here: `crates/ostrel-sdk/src/responder/session.rs:409` `carry` waits for the Welcome with no bound, and `carry` has no shutdown arm either (separate bug: SIGTERM not honoured, drain cannot finish). The user routed these to a merge agent.
- Pointers: the user wants all mutation proofs against a tree without the fix (instance fourteen was mine: I compared against a post-fix commit once and redid it from `bf70b293c`); capture raw and filter at read time; a queued job reads its files when its container starts, not when queued; never wait on `pgrep -f` of a worktree name.

## State of processes

Nothing of mine is running. Watchers of mine and of the helper were killed; the helper was told to park and to leave pid 18206 alone. The only live process is pid 18206 (see above). If `ps` shows anything else named `cargo-run.sh m9e` or a `sweep.log` watcher, it is not from this park.
