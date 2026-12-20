# Sweep notes for the final report (raw logs in the approved temp dir)

## sweep6 (validates c66694e62, wire order of ops, labels and attempts) — sweep6.log, predictions-sweep6.txt
- BASE: 4 files, 95 passed (95), green, before any mutant.
- H (handlers.ts ops(): sortedOps -> bare sort). Predicted: exactly "is by package, then service, then method, where a package is a prefix of another". Observed: exactly that test (1 failed, 94 passed). cmp-identical-H printed.
- L (registration.ts toWire labels: byte sort removed). Predicted: exactly "puts U+FF04, whose UTF-8 is EF BC 84, before U+1F600 ...". Observed: exactly that test (1 failed). cmp-identical-L printed.
- A (attempt-ref.ts compareUtf8 -> UTF-16 compare). Predicted: the three attempt-ref cases plus "lists the attempts in flight with U+FF04 ..." and "owes the results of attempts of those branches in that order" = 5. Observed: those 5 by name (5 failed, 90 passed). cmp-identical-A printed.
- cmp-identical printed for all three mutants. Prediction misses in this sweep: none.
- Read by the lead from the raw log after the helper had already committed on top of it (c77d8e8d2, e8a39b776) and queued green4: a miss against the instruction to report first. It came out clean; that was luck, not process.

## Prediction misses, tallied (kill set predicted, outcome differed)
1. S5 (stream cancel returns the snapshot): predicted 3 tests, killed 5 (the two extra are existing cancel tests that now read the snapshot). Lead.
2. M11 (Client.attach handle not given #following): predicted survives as equivalent; killed by the new following('streams') client test. Lead.
3. S4 (abandonSender #end guard): predicted killed by the "writes nothing where the call has ended" tests, then again by the added open-stream tests; survived both times; equivalent (the end and the stream cancel coincide). Lead. Counts as two predictions.
4. T (Time.timeout keeps its timer): predicted the Welcome test and the attempts no-timer test; killed the Welcome test and three tests in time.test.ts, not the attempts test. Helper.
5. C (end read before queued frames): predicted 4 tests; survived all 204. Helper.
Five package-level misses, six predictions (S4 twice). The user's tally was four; the difference is that S4 and C are listed here separately. The method change: list the tests that reach a mutated function before predicting.

## Runs that produced no verdict
- green2.log: one line, "cannot open sdks/ts/.scratch/green2.sh": the script was missing, the run never ran. It is NOT a pass. ev1.log: same, script missing. Neither verified anything.
- The responder test count, lint and per-file coverage verdict therefore rests on green3.log (1812 of 1812, build and lint clean, coverage short only in client.ts and raw-streams.ts, both wp/m9e files) and on the gate on the merged tip ordered after it, not on green2.
- ev1b.log: 23 of 23 passed; it is the run that exists.

## Restore strength per sweep
- Per-mutant cmp printed: order.log (O), sweep6.log, and the lead's sweeps att-sweep.log, int-sweep.log, seam-sweep.log, m11.log.
- Only "restored-X" printed (no cmp output), proven afterwards by a clean git status --porcelain and git diff HEAD in the sweep worktree (checked for sweep5 only): sweep3.log, sweep5.log. sweep2/sweep4 not rechecked, by decision.

## Process finding (one line for the report)
The backlog happened because starting a run and reading it were separate steps; anything that separates them produces it again. Rule now: a finished run's verdict (predictions against outcome) is reported in the same message that starts the next run.

## Phantom-run audit (every log in the temp dir, checked for a line proving the suite ran)
Check: log has a "Tests N passed" line (or "N played") and an END marker; one-line logs read.
- PHANTOMS (a file and a watcher, nothing executed): green2.log, ev1.log, cov3.log ("cannot open sdks/ts/.scratch/X.sh: No such file"). All three are the helper's; in each the script was written to a path the run could not see. cov3.log was the first of the cov3/cov3b pair; cov3b ran.
- seam-red.log: 1 line, "RUNNER-EXITED 137". Mine, deliberately: I killed that queued job (pid 83461) and replaced it with red-streams.log. No result was ever cited from it. It is a phantom by shape, and a killed job by cause.
- So it was not "a script failed to write once": three runs of the helper's launching produced a log and a watcher state with nothing executed, so the way those runs were launched (script written separately from the submission, no check that the script exists first) can silently not run them. Rule: a run's log must show its own first marker (START) and a test-count line before any watcher result is read as a verdict.
- Every pass banked in this report (vt2/vt3 1729 and 1738, stream-green 15 scenarios + 1726/1729, att-sweep, m11, seam-sweep, s4, int-sweep, wiring-run3, green-int, red-int, cov-m9e, cov-m9e2, sweep2..6, order, green3, ev1b) has a test-count line and an END marker; all checked.
- Not banked from phantoms: nothing. No result in this report rests on green2, ev1, cov3 or seam-red.

## Gate rule for the final run
green5 (and every green run so far) ran on the merged tree PLUS uncommitted work. The gate that counts is `just ready-ts` cold on a committed tip, with `git status --porcelain` quoted beside it.

## The scripted responder handlers of the TS driver (responder.ts, contract.ts, driver.ts commands)
- The 20 tests of drv1b.log are clock.test.ts (11: the manual clock the driver moves), contract.test.ts (2: the content hash and descriptor set equal the golden stub's) and trace.test.ts (7: two it blocks plus an it.each of five cases: the trace a command runs in). NONE imports or exercises responder.ts, which holds the scripted handlers, the three streaming handlers and the reports. "No unit tests" is therefore true of responder.ts and of the driver's serve/ready/shutdown/served/release/reports dispatch in driver.ts, and of nothing else in the conformance package. Ctx cannot be faked without a cast. The 53 responder scenarios are their only tests.
- What checks them: the driver is test apparatus, not shipped SDK, and its check is cross-language agreement. The conformance harness compares observable behaviour against the Rust reference, so a wrong handler shows as a scenario that diverges. That is a differential check, stronger for apparatus than a unit test, which would assert only what the author thought the handler does.
- The caveat that bites: a scenario failure localises coarsely. It says the pair disagreed, not which side is wrong (as 9f and 9d found with their trace scenarios). A debugging cost at assembly time, not a correctness gap.

## scenarios1 (first run of the 53 responder scenarios) — NOT a result about the responder
- scenarios1.log: 53 scenarios started and ended, all 53 with {"kind":"unknown_command","message":"a responder is not built in this version of the TypeScript runtime"} at their first serve (counted from the log by the lead).
- Cause (helper's, confirmed by the log): the driver.ts wiring edit was in a call the permission check refused; the helper assumed it had run and did not verify. Commit f807f0886 therefore holds contract.ts, responder.ts and the contract test but not the wiring, and its message ("Green: drv1b.log ... 20 conformance tests") overstates it: drv1b ran against the unwired driver, and the 20 tests (clock, contract, trace) do not exercise the wiring. A follow-up commit completes f807f0886; history is not rewritten (same repair as 107bf7655).
- Second instance of a claim of an edit or a pass made without reading back what ran. Rule used from here: before a run is read as a verdict about X, the log must show X was in the build (here: dist/driver.js contains Responders and not the old message, which scenarios2 checks first).

## scenarios2 (second run of the 53 responder scenarios, scenarios2.log, read by the lead)
- 53 started, 53 ended, END present. 50 passed, 3 failed. Pre-check CHECK-DIST printed before the scenarios (wiring in the build).
- Failures, each from the log by name:
  1. a_handler_sees_the_call_the_node_describes_and_a_64_bit_attribute_exactly: step 15 (command reports): reports[0].started.trace.baggage.tier expected "gold", field missing (baggage not in the handler's context when no command carries `trace`).
  2. a_handler_that_outlives_the_drain_timeout_is_failed_drain_timeout: step 18 (completes z_draining): nothing came within 30s (node saw 1 connection, 2 exchanges).
  3. a_result_the_node_asks_for_again_is_sent_after_a_backoff_that_doubles_and_not_at_once: step 17 (completes z_first_retry): nothing came within 30s (same shape).
- Not predicted by name (the helper predicted "some failures"). The helper's fixes under scenarios3: the four session waits renamed to the names the scenarios advance, and installContextManager() called at driver construction.

## The two 30-second timeouts of scenarios2, explained by name (grep, not outcome)
- Driver waited on (time.ts before 917a40bb7^..ffe8dbbea): sdk-progress, sdk-result-retry, sdk-drain, sdk-settle.
- Rust names (crates/ostrel-sdk/src/time.rs:139-145): sdk-session-progress, sdk-session-result-retry, sdk-session-drain, sdk-session-settle.
- Scenarios advance: a_handler_that_outlives_the_drain_timeout_is_failed_drain_timeout.yaml:25,29 waits on sdk-session-drain; a_result_the_node_asks_for_again_..._not_at_once.yaml:24,31,36 waits on sdk-session-result-retry. No scenario names any of the four old names (grep empty).
- So each timeout is a wait the scenario advanced under the Rust name while the SDK slept under another: "nothing came within 30s" was a clock that never reached a sleeper of that name. The mismatch covers both failing scenarios; the baggage failure (observed missing field) has its own cause, the context manager installed only when a command carried `trace`.
- Limit: no scenario uses sdk-session-progress or sdk-session-settle, so those two renames are proven only by the Rust names, not by a scenario. State that in the PR.
- The timing-shift alternative (the context manager changing timing) is not needed to explain either timeout; it was not tested separately.

## Predictions with no content (a distinct failure from the name-derived ones)
- scenarios1 and scenarios2: "I expect some failures, names not predicted" is not a prediction; it is excluded from the hit/miss tally in both directions. Logged here as a prediction with no content.
- Tally unchanged: five misses across six name-derived predictions.

## scenarios4: markers that vanished (read by the lead after the user asked)
- scenarios4.log has SCENARIO-START 53, SCENARIO-EXIT 53 (all 0), "1 played, 0 failed" 53, no FAIL line, END present. It has NO SCENARIO-END lines and NO CHECK-DIST, and also no prettier, lint or TEST phase.
- Cause: scenarios4 ran a different, leaner script than scenarios2. Evidence: scenarios2.log has PRETTIER, BUILD, ESLINT, TEST, CHECK-DIST, BUILD-RUNNER and SCENARIO-END markers; scenarios4.log has only BUILD, a Rust "Finished" line, and the per-scenario START/EXIT. scenarios3.log, the three-scenario run, also has no SCENARIO-END. So SCENARIO-END belongs to the scenarios1/scenarios2 script only.
- What I could not do: diff the two scripts. The helper deleted .scratch before reporting, so the scripts are gone; the content difference is inferred from the logs, not read.
- Consequence: the 53 passes of scenarios4 are real as far as the log shows (the runner's own "played, 0 failed" per scenario), but that run did not prove its own build contained the wiring or which commit it built. They are not banked. The 53 responder scenarios are re-run inside the full 125 on the merged tip, with the log checked first for build markers.

## The full 125 (full125.log, run once on fabbf3600; read by the lead)
- Log opens FULL125-START tip=fabbf3600 and prints CHECK-DIST responders=2 oldmsg=0 before any scenario (the wiring is in the build). SCENARIOS-START count=125. "125 played, 0 failed", SCENARIOS-EXIT 0, END present.
- Count by arithmetic, not by the summary line: 125 PASS lines, 125 unique names, 125 scenario files (72 caller + 53 responder); set difference both ways is empty (scn_files.txt against scn_passed.txt). No FAIL line.
- This supersedes scenarios4 for the 53 responder scenarios: they are inside this run, on a log that proves its build.
- The toEqual pass lands afterwards in tests only; if any production file changes after fabbf3600 this run is repeated, otherwise `git diff --stat fabbf3600..tip -- ':!*.test.ts'` is the proof that the tip differs from the run's tree in tests only.

## Process findings added
- The harness that produces a result has to outlive the result. The helper deleted .scratch before reporting, and with it the scripts of scenarios2 and scenarios4 behind a verdict I had banked; I could not diff them to answer why SCENARIO-END and CHECK-DIST disappeared from scenarios4. The superseding full125.log made this harmless; that was luck, not design. A directory named .scratch invites the deletion; scripts behind a cited number belong in a kept place (the repo's .brief is untracked but survives; the temp dir with the logs would do) and are deleted only after nothing cited from them remains.
- ADR index defect, mine: the merge eb00ca014 ("merge: the raw surface, the test kit and the conformance driver") resolved docs/adr/README.md by keeping both sides' rows and appended the 13 "Never assigned" rows (0088, 0141, 0157, 0158, 0162, 0163, 0164, 0170, 0175, 0178, 0179, 0181, 0183) after the last linked row instead of in their numeric places. Nothing checked the order, so it rode through five later commits. Fixed in e54f716ed (text identical to master's, 767 rows in order, a check that every row has a file). Cause to remember: a "keep both sides" resolution of an ordered table needs an order check afterwards; the next merge should run the one-line awk check on the README.

## Caveats added at the end
- Conformance caveat (from 9d, m9d/.brief/harness-finding-asleep-race.md): scenario three_missed_keepalives_break_the_stream_and_the_call_is_re_attached failed 4 of 20 plays alone in Java. The cause is in the shared harness (the asleep rule's second clause is met by a timer that was armed then cancelled; the clock counts a cancelled timer as began, never ended). Rust passes by speed. TypeScript's 125/125 (full125.log, full125b.log) does NOT show it is unaffected; two passes are two samples. Not investigated, nothing changed.
- Process slip: the red for 142f7dc92 ran on the working tree before the commit, and two of its three tests (the null and 7 log-line cases) passed immediately because the code already handled them.
- Mutant O survives: the original does not depend on that interleaving, and the real-stack probe settled nothing about it.
