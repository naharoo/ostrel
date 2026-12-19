# 9e handoff (parked 2026-12-20, by the orchestrator)

Branch `wp/m9e`, worktree `/Users/naharoo/Projects/octobi/ostrel-wt/m9e`. Nothing of mine is running; the helper's sweep (pid 18206) has finished and was read (below).

## Tip and what is committed

- Tip before this note: `a3dde526f` (the red set below). This note is committed on top of it.
- Merged: caller half, testkit (`eb00ca014`), streams (`05dde7ca0`), responder (`475a93e0d`). Full suite after the responder merge: 75 files, 1620 tests, green (filtered capture, so read it as "no failure line seen", not as a raw result).
- `a3dde526f`: RED set in `sdks/ts/packages/sdk/src/propagation.test.ts` (see hook-red3 below). Deliberately red; no code for it yet.
- Not yet merged from `wp/m9`: tip `d6377d63` (known conflicts: `docs/adr/README.md`, `sdks/ts/.gitignore`; keep both sides).

## Uncommitted, and where

- `m9e-responder` worktree (`/Users/naharoo/Projects/octobi/ostrel-wt/m9e-responder`, branch `wp/m9e-responder`, tip `dccca1f4c`): modified `sdks/ts/packages/sdk/src/responder/trace-header.test.ts` and `trace.test.ts` (tracestate cases from the opentelemetry 0.33.1 source, the `receivedBaggageText` round-trip cases, split blank-character fixtures). These are NOT in `m9e`. The corrected fixtures ran in the sweep below (BASE green). Scratch: `.scratch/` in that worktree.
- `m9e` itself: clean apart from this note.
- `m9e-streams` worktree: clean; only untracked scratch `mut.sh`, `mut2.sh`, `spike`.
- Outside the repo, kept on purpose: `ostrel-wt/M9E-HARNESS-PROPOSAL.md` (option B, already routed by the user; needs nothing more).

## The sweep: FINISHED, read (supersedes any "queued" wording elsewhere in this note)

Pid 18206 finished at 03:33 while I was parking; it is no longer running. Log: `/Users/naharoo/Projects/octobi/ostrel-wt/m9e-responder/sdks/ts/.scratch/sweep.log` (614 lines, markers `BASE-START` l.6, `TRIM-START` l.147, `LENGTH-START` l.428, `END` l.614), copy in `/private/var/folders/x_/2_dp5k0j7rv7rw1xf7rzn7wh0000gn/T/opencode/sweep.log` (same 76537 bytes). Read by me after parking, from the raw file, not filtered at capture.
- BASE: green, 130 of 130 in `trace-header.test.ts`, with the corrected fixtures. So the parser already implements these rules and the new cases are characterisation tests; their value is the mutants. Nothing was red-first here.
- TRIM (`.trim()`): 12 failed, 118 passed, as predicted: the six leading-blank cases ('a blank other than space and tab before a member lands in its key...', 6 cases, `expected ParsedTraceState{} to be undefined`) and the six trailing-blank cases ('one after a member stays in the value...', 6 cases, `a=1` vs `a=1<blank>`, shown for a space-like, `\u000b`, `\f`, `\r`, `\n`). The log truncates the names after "key," and so I read the per-blank identity only from the `→ expected` lines, not from case titles: confirm the six blanks per group by name before quoting it as exact.
- LENGTH (`value.length`): 2 failed, 128 passed, as predicted: 'takes a value of 128 characters of two bytes each and one more byte' and 'takes a value of 512 bytes, which is 256 characters of two bytes each'. The 256-byte `\u00e9` x128 case stayed green.
- Restore: `MUTATION APPLIED` printed, `CMP-IDENTICAL trim` printed in the log; `git status --porcelain` on `trace-header.ts` printed nothing when I checked after the run. I did not separately find a `CMP-IDENTICAL length` line in the lines I read (the log is cut at `LENGTH-START`, then `END`); the porcelain check after `END` is clean, which covers it, but read lines 428-614 for it.
- The test files are still uncommitted in `m9e-responder` (`trace-header.test.ts`, `trace.test.ts`); nothing from the sweep has been committed there. That worktree's agent is parked.

## hook-red3 (read, raw file kept as `.../T/opencode/hook-red3.txt` and `hook-red3.final.txt`)

`propagation.test.ts`: 9 failed, 14 passed, 23 total. All nine are `AssertionError`; the log holds no `tsc` or eslint output (they print nothing when clean; vitest ran to its `Duration` line).
- The 13-key read-back PASSED: `@opentelemetry/api` 1.10.0 holds every key (space, `=`, `,`, `;`, tab, `é`, empty), so the filter has to be ours; in Rust the library refuses non-token keys.
- RED: the seven rejection cases (`bad key`, `bad=key`, `bad,key`, `bad;key`, tab, `é`, empty), each sent next to `good=1`; the all-refused-no-span case (sent `bad key=1`, wanted no trace); the received-text forwarding case (`b=2, a=1;p=x,k=%c3%a9` went out as `a=1;p=x,b=2,k=%C3%A9`).
- PASSED already, so characterisation and not red-first: the properties-per-member test and the add-a-member test (the helper's code already builds each entry with its own metadata; the properties test reads `a`'s and `b`'s metadata back before encoding), and the control (upper-case, leading `-`/`_`, `+` and punctuation keys are tokens and are sent).
- NOT verified: that each red case is red for exactly the reason in its commit message beyond reading its `Received` value. Mutation checks on the green wiring are not done.

## Remaining work, in order

1. Wiring in `sdks/ts/packages/sdk/src/propagation.ts`: `baggageOf` = `receivedBaggageText(active) ?? <encode the members>` (`receivedBaggageText(active: Context): string | undefined` is in `responder/trace.ts`, already merged); drop members whose key is no Rust token (`!#$%&'*+-.^_` + backtick + `|~` and alphanumerics; non-empty). All-refused with no span: no trace field at all. Then run the 9 red cases green, and mutation-check: forwarding, each key class, token control, properties-per-member (mutate to drop metadata on edit). Mutations only against a tree without the fix, per the milestone rule; pristine copies via `mktemp`.
2. Bring the helper's uncommitted tracestate/blank-fixture tests into `m9e` (merge `wp/m9e-responder` after the helper commits them). The sweep is read (below). Known fixture rules: a trailing blank stays in the value (`a=1\n` parses, exact `serialize()` string), a leading blank lands in the key and empties the state. Check the 32-piece cap counts empty pieces (source: `split_terminator(',').take(32)`).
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

Nothing of mine or the helper's is running: both watchers were killed, the sweep job (pid 18206) finished by itself, and `ps` after that showed no `cargo-run.sh m9e*`, no `sweep.log`/`hook-red` watcher and no `ostrel-build-m9e*` container. Other worktrees' jobs (m9d, m9d-mut, m9) are theirs.
