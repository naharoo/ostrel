# M9 review: cross-SDK conformance harness

Scope: `crates/ostrel-sdk-conformance/`, `sdks/conformance/` (PROTOCOL.md, vocabulary.md, README.md, 72 caller + 53
responder scenarios, selftest, vectors), `just sdk-conformance`, the CI `sdk-conformance` job, and ADRs 0920–0925.
0926–0929 and 1045 are not on this branch. Worktree `m9`, tip `251843db7`. This was a read-only review.
Nothing was compiled or run. Each finding below comes from reading the code, the h2 0.4.21 source in
`~/.cargo/registry` (the version `Cargo.lock` pins) and greps over the scenarios. Scratch scripts are in
`m9-review/conf-scratch/`.

## Findings, in priority order

### [MUST] The `asleep` phantom-timer race is not fixed on this branch: not at the root, not by a zero advance, and there is no `began: n`
- **Where:** `crates/ostrel-sdk-conformance/src/manual_clock.rs:139-140`, `:221-224`, `:253-262`; `sdks/conformance/PROTOCOL.md:34`; `sdks/conformance/README.md:144-146`
- **What breaks:** `Sleeping::poll` increments `began_since_advance` on the first poll (221-224). `Drop` (253-262) removes the sleeper from `asleep` and `woken` but never takes back the `began_since_advance` count. `is_settled` then returns `asleep >= wanted || (began >= wanted && asleep == 0)` (140). So a timer that was armed and then cancelled since the last advance satisfies `asleep` even though no timer of that name is asleep. The TS clock (`sdks/ts/conformance/src/clock.ts:46,100`) and the Python clock (`sdks/python/conformance/conformance_driver/clock.py:87,134`) implement the same rule, so every port has the race.
- **State on this branch:**
  - `grep -rn "ms: 0}" sdks/conformance/scenarios` finds nothing, so there is no zero-advance workaround.
  - `asleep` takes only `wait` and `count` (`rust_driver.rs:583-592`, `PROTOCOL.md:34`); no scenario uses `began`, so `began: n` is not present.
  - No ADR 1045 exists (`ls docs/adr | grep ^104[5-9]` is empty).
  - `manual_clock_test.rs` has no test that a dropped wait leaves `asleep` unsatisfied. That test would fail against the current code, which is the missing red test.
- **Scenarios with the race today:**
  - `caller/three_missed_keepalives_break_the_stream_and_the_call_is_re_attached.yaml:19-22`: `asleep sdk-keepalive-silence` right after `command: result`, with no advance since the start. The silence timer that the read of Accepted armed and then dropped counts as "began". Java reproduced it 4 times in 20 plays.
  - `caller/a_stream_that_is_silent_for_three_intervals_before_accepted_ends_the_keyed_call_and_is_not_sent_again.yaml:16-19`: `asleep` right after `send keepalive`. Here the old silence timer is still asleep and satisfies the first clause before the SDK re-arms. This is a different mechanism, and a zero advance would not fix it. Java reported about 40 %.
- **All 44 `asleep` steps were classified** by their preceding step and the last advance (script `conf-scratch`, output summarised):
  - None follows `next_item`, `next_branch`, `stream_response` or `collect_broadcast`. Only the one above follows `result`.
  - Two follow `send` (`result_ack`) in `responder/a_result_the_node_asks_for_again…:24,31`. By reading they are causally safe: there is no earlier `sdk-session-result-retry` timer to drop, and the advance at step 19 ended the first retry timer rather than dropping it. That holds only if no port arms and drops a result-retry timer.
  - Seven follow `command: reports`, and eight `sdk-session-heartbeat` waits follow an `expect` of a frame the responder wrote (for example `a_result_is_kept…:30,37`, `a_held_cancellation…:39`, `the_heartbeat_comes_every_interval…:30`). These are safe only if no port re-arms the heartbeat when it writes a frame, which is the "fresh timer versus reset deadline" assumption. `PROTOCOL.md` does not state that constraint.
- **Docs that state something false:**
  - ADR 0921:23 justifies the second clause as "the command accepts 'began and ended'", but the code accepts "began". A timer that began and was dropped never ended.
  - `manual_clock.rs:143-144` says "which is what a wait of no time looks like". It is also what a cancelled wait looks like.
  - ADR 0921 Consequences: "wait for the timer to be asleep and move the clock past it, which no real-time test can do without a flake". The rule itself flakes.
- **What I would do:**
  - Fix it at the root, in the reference clock and in both port clocks: count only a wait that was due on its first poll toward the second clause (`ended_without_sleeping_since_advance`), or decrement on `Drop`. Write the red test first: poll, `Pending`, drop, then assert `settled(name, 1)` is still pending.
  - Correct ADR 0921, `PROTOCOL.md:34`, `README.md:144` and the doc comment.
  - The second scenario needs its own fix (`began: n` or equivalent). Until then, the "125 played, 0 failed" result for any port cannot be stated as clean.
  - Note that `every_shipped_scenario_passes_against_the_rust_sdk` (`tests/shipped_scenarios.rs:107`) is part of `just ready`. It plays 6 scenarios at once, so the done-gate itself carries this race, and Rust "wins by speed".

### [MUST] The half-close-then-reset verdict is not order-independent, although README, the node docs and the assembly notes say it is
- **Where:** `crates/ostrel-sdk-conformance/src/node.rs:788-853` (`reading_request`), `:45-47`, `:237-249`; `src/runner.rs:272-289`, `:527-544`; `sdks/conformance/README.md:56`
- **What breaks:** `reading_request` uses `tokio::select! { biased; reset = poll_reset …` with the reset arm **first** (803-813). `half_closed` is set only in the `body.data()` → `None` arm (831-841).
  - In h2 0.4.21, `State::recv_reset` moves a stream that saw END_STREAM to `Closed(ErrorAfterEndStream)` (`h2-0.4.21/src/proto/streams/state.rs:288-294`).
  - `ensure_reason` then reports the reset for that state (state.rs:475), so `poll_reset` is `Ready`.
  - So when the client's END_STREAM and RST_STREAM have both been processed by the connection task before the reader task is polled, the biased reset arm wins. `record_reset` runs with `half_closed == false`, and `EndState::read` yields `Reset { after_half_close: false }`. `reset_as_wanted` (runner.rs:536) then **passes** a `reset` or `reset:CANCEL` step.
  - Only when the reader saw the `None` first (separate reads, or the reader won the scheduling race on the multi-threaded runtime) does it get `after_half_close: true` and fail.
  - The verdict therefore still follows segmentation and scheduling. This is the same mechanism the assembly notes describe for the old code ("one read gave a reset (the reader's reset arm is biased first)"), and the rework did not change it.
- **False claims:**
  - README:56: "fails the step … in every run and whichever order the two frames arrived in".
  - node.rs:45-47: "whether the node reads them in one chunk or two is the kernel's business".
  - runner.rs:272-275: "the only reading that does not depend on how the two frames were chunked".
  - `.brief/assembly-notes.md:133-134`: "fails … in every run".
- **The test does not reach the case:** `node_test.rs:218-245` holds only the two-reads order open (it waits for the half-close before sending the reset). No test covers both frames processed before the reader runs.
- **Change that would go unnoticed:** an SDK that ends an abandoned stream with `close_sender` and then `RST_STREAM(CANCEL)` in one flush. This is likely with h2 clients, which coalesce writes. It would pass `detach_gives_the_node_five_seconds_to_close_the_stream.yaml:26`, `three_missed_keepalives…:26`, `a_stream_that_is_silent…:23` and every responder `end: reset` step, most of the time.
- **Second effect of the same biased arm:** a DATA message the client wrote immediately before a reset and was processed together with it is never pushed to the inbox, because the reset arm returns at 806-807 without draining the buffered data. A correct SDK's last frame can then be lost and a `expect frame` step times out. This is another scheduling-dependent verdict.
- **What I would do:**
  - In the reset arm, drain `body` first: read the buffered data and the `None` until data reports end or error, and set `half_closed` from it.
  - Alternatively, record the half-close from h2's stream state rather than from which arm won.
  - Add a red test that makes the client write END_STREAM and RST_STREAM in one flush, condition-ordered by waiting on `node.until_quiet()` or the reset before the reader is allowed to run, for example by accepting the exchange only after both are written.

### [MUST] An end the client wrote and no step read is never checked after the run, although README and ADR 0922 say it fails the scenario
- **Where:** `crates/ostrel-sdk-conformance/src/runner.rs:451-507`; `node.rs:226-233`; `sdks/conformance/README.md:106`; ADR 0922:17
- **What breaks:** half-closes and resets go into `EndState` (`record_half_close` and `record_reset`, node.rs:265-277), not into the inbox. `Play::finish` checks unclaimed rpcs, `exchange.unread()` (inbox messages only), strays, driver problems and the exit status. It never reads `client_end()`, and the only callers of `client_end` are `until_ended` and the `ended_with` step (`grep -rn client_end` confirms this). `expect_none {stream}` (runner.rs:356-364) also checks only messages.
- **False claims:** README:106 says the scenario fails on "a frame, half-close or reset on an accepted stream nobody read". ADR 0922:17 says "Before that moment an unread end is still a failure".
- **Change that would go unnoticed:** `drop_sender` writes the cancel and then half-closes, behaving like `close_sender`. `caller/a_sender_dropped_unclosed_cancels_the_call.yaml:19-21` reads the cancel and then `send`s `final`, and nothing reads the half-close that arrived before `final`. More generally, any half-close written after the last read step and before the node's last frame passes. A reset in that window is caught only incidentally, when a later `send` fails.
- **What I would do:** in `finish`, fail on any exchange whose `client_end()` is `Some` and that no `expect end` step consumed. Track consumption on the exchange. Add a selftest `failing/unread_end.yaml` that names the exact message.

### [MUST] CI plays only the Rust driver: the TypeScript and Python drivers are never played by any CI job or gate
- **Where:** `.github/workflows/ci.yml:49-58` (`matrix: lang: [rust]`); `justfile:233` (`ready-all: … (sdk-conformance "rust")`)
- **What breaks:** the job comment says "a port adds its language here when its driver exists". `just sdk-conformance` already supports `ts` and `python` (`justfile:72-75`), and both drivers are merged.
- **Evidence:** `grep -rln "sdk-conformance\|ostrel-sdk-conformance"` outside the crate and docs finds nothing in `sdks/ts` or `sdks/python`. Neither `npm run ready` nor `sdks/python/ready.sh` plays the scenarios.
- **Consequence:** "TypeScript 125/125, Python 125/0" exist only as local logs. A TS or Python change that breaks the protocol merges green.
- **What I would do:** add `ts` and `python` to the matrix, with Node 22 / Python 3.11 setup, and to `ready-all`.

### [MUST] The selftest asserts exact failure messages under a 3-second real-time bound that also covers steps meant to succeed
- **Where:** `crates/ostrel-sdk-conformance/tests/selftest.rs:17`, `:107-117`, `:119-203`
- **What breaks:** `failure_of` runs the real selftest driver with `bound: BOUND_OF_AN_IDLE_RUN` (3 s) and then `assert_eq!`s the whole message, for example `"step 3 (expect from s1): at \`header.op\`…"`. Every earlier step in those fixtures is expected to succeed and is waited on with the same 3 s bound: the `raw_invoke` commands, `accept`, `until: {exchanges: 2}` in `failing/absence_broken.yaml`, and `until: {refused: 1}` in `failing/counted_beyond_its_bound.yaml`.
- **Consequence:** under load, for example nextest running the whole workspace in parallel or the shipped suite's own 6-way parallelism, a step that takes more than 3 s yields "step 1 …: nothing came within 3s" and the test fails. The bound is deciding the verdict, not only how fast a failure is reported. This violates the deterministic-tests skill.
- **What I would do:** use `GRACE` (60 s) for `failure_of`. Keep the short bound only in `never_sent`, the one fixture whose expected failure *is* the timeout, and there assert the message prefix rather than the "3s" text.

### [MUST] Several fail paths of the runner and driver are not exercised by any test: deleting them would leave every test green
- **Where:**
  - `crates/ostrel-sdk-conformance/src/runner.rs:490-494` (strays)
  - `:495-499` (`driver.problems()`: a line on stdout that is not protocol)
  - `:500-505` (driver exits non-zero after `quit`)
  - `src/driver.rs:26-35` (`ExitedBeforeReady`, `ReservedArgument`, `ArgumentsNotAnObject`)
  - `driver.rs:262-268`, `:293-297` (problem lines)
- **Evidence:** `grep -rn "no part of the protocol\|no JSON object\|exited with\|opened a path\|ExitedBeforeReady\|ReservedArgument\|ArgumentsNotAnObject" src/*_test.rs tests/` returns nothing. There is no `driver_test.rs`. The selftest driver has no command that writes junk to stdout, exits non-zero on `quit`, or opens an unknown path (its commands are `echo`, `fail`, `crash`, `raw_*`; `selftest_driver.rs:3`).
- **Change that would go unnoticed:** removing the `problems` check means a driver that prints debug output or a malformed answer line passes. Removing the exit-status check means a driver that panics during shutdown passes. Repo rule 2 says every unsupported case must be tested as failing loudly with its exact error.
- **What I would do:** add selftest driver commands (`garble`, `exit_on_quit:<code>`, `raw_invoke` with an arbitrary path) and `failing/*.yaml` fixtures with exact messages, plus driver unit tests for the three `DriverError`s.

### [SHOULD] Closing the listener frees its port while the scenario still dials it, so a concurrent node can bind the same port
- **Where:** `crates/ostrel-sdk-conformance/src/node.rs:658-666`; `scenarios/caller/a_node_that_is_not_listening_ends_the_call_unavailable_with_nothing_executed.yaml:13-16`; `selftest/selftest_closed_listener.yaml:7-9`
- **What breaks:** `connections: closed` drops the `TcpListener`, which frees the port. The SDK then dials that address and the scenario expects "connection refused". `shipped_scenarios.rs:25` plays 6 nodes at once, and other tests bind port 0 concurrently, so another node can be given the freed ephemeral port. The SDK would then connect to a different scenario's node: this one would not see UNAVAILABLE/NO, and the other would fail with "opened what no step accepted".
- **Severity:** the probability is low, but it is the bind-0, release, reuse class the skill forbids.
- **What I would do:** keep the port reserved. After dropping the listener, bind a non-listening socket to the same address with `socket2` (`SO_REUSEADDR`, `bind`, no `listen`), so connections are refused and the port cannot be reused.

### [SHOULD] "No shipped scenario passes against a driver that does nothing" proves much less than its doc says
- **Where:** `crates/ostrel-sdk-conformance/tests/shipped_scenarios.rs:1-3`, `:128-145`; ADR 0920:39-40
- **What breaks:** `--idle` answers every command `ok: null` (`selftest_driver.rs:67-69`). Every shipped scenario starts with `connect` + `accept Token` or a `serve` that is waited on, so every one fails at step 1 or 2. The test cannot detect a scenario that never asserts the outcome it is named for; it only detects a scenario with no waited step at all.
- **False claim:** the module doc calls a scenario that passes against it "a scenario that cannot fail", implying the converse is proven.
- **What I would do:** reword the doc and ADR 0920 to say what is proven. If vacuity is to be proven, use per-scenario mutants: a driver mode that answers the last `completes` and `result` of each scenario wrongly.

### [SHOULD] `load_directory` silently skips any file that is not `*.yaml`, and the shipped count is not pinned
- **Where:** `crates/ostrel-sdk-conformance/src/scenario.rs:384-390`; `tests/shipped_scenarios.rs:70-84`
- **What breaks:** a scenario saved as `foo.yml` (or `.YAML`) is never loaded or played, and no test notices. `the_shipped_scenarios_load_and_there_are_some_of_each_side` only asserts that each side's file count is non-zero; it does not compare the file count with the loaded count. The README index test catches it only if the author also listed it in README.
- **Today:** no such file exists (my scratch script listed every non-`.yaml` file under `scenarios/`: none).
- **What I would do:** fail the load on any regular file under the scenarios directory that is not `.yaml`, or assert that the per-side file count equals the loaded count.

### [SHOULD] The runner has unbounded waits: a driver that never says ready, ignores `quit`, or leaves stderr open hangs the whole run
- **Where:** `crates/ostrel-sdk-conformance/src/driver.rs:137-141` (spawn waits for ready or close, no bound), `:226-239` (`quit` waits for stdout close, no bound), `:247-251` (`stderr_of_an_exited_driver`, no bound; a grandchild of `run-driver.sh` holding stderr would block it); `src/runner.rs:58-60`, `:451-458`
- **What breaks:** none of these goes through `Play::waited`. A hang is not counted as a pass, but it stops the run: no `N played` line and no JUnit file. CI reports only the 30-minute job timeout. `Action::Send` (runner.rs:179-189) also awaits flow-control capacity without the bound.
- **What I would do:** wrap spawn, quit, the stderr read and send in `waited`, with a message naming the driver.

### [NOTE] The scenarios' `completes` steps for `asleep` do not check the answer
`completes: {command: z_…}` with no `result` appears 44 times; it passes for any `ok`. That is acceptable because `asleep` is a synchronisation step, but asserting `{asleep: 1}` would at least turn a phantom answer (`asleep: 0`) into a visible mismatch for timers with a non-zero draw. It would reduce the race, not fix it.

### [NOTE] The `asleep` command reads `count` loosely
`rust_driver.rs:585`: `count` is read with `as_u64().unwrap_or(1)`, so `count: "2"` or `count: -1` silently becomes 1. `vocabulary.md:5-6` says an ill-typed argument is `err` kind `argument`.

### [NOTE] The runtime-range vectors are sound in Rust; only the count is loosely pinned
`crates/ostrel-sdk/src/runtime_range_test.rs:218-241`:
- `include_str!` means a missing file is a compile error.
- It asserts `cases.len() != 0`, iterates every case, panics on an unknown `expected`, and fails on a mismatch with the pair in the message. An empty file fails.
- Rust pins only "non-zero" where Python (`test_runtime_range.py:21`) and TS (`runtime.test.ts:28`) pin 85, so a truncated file passes Rust only.
- The 85 cases hold 82 distinct pairs: three duplicates (`^0.1.0`/`0.2.0`, `^1.2.3`/`2.0.0`, `^0.0.3`/`0.0.4`), each with the same expectation. ADR 0953's "85 shared vectors" is really 82 distinct ones.

### [NOTE] The "N played" count is honest
`main.rs:106-124`: `cases` holds one entry per scenario actually run, and the count is `cases.len()`. Any `Err` is a FAIL; there is no path from an error or crash to a PASS. Specifically:
- A waited command answered `err` fails (`runner.rs:413-415`).
- An unknown command is answered `err unknown_command` by the Rust driver (`rust_driver.rs:616`), so a waited unknown command fails.
- A driver that exits fails through `DriverError::Exited`.
- Every `wait: false` command in the shipped scenarios has a `completes` (`conf-scratch/uncompleted.py`: none missing).
- Each scenario gets a fresh `Node` and `Driver` (`runner.rs:46-60`), so no node, backend, port or captures are shared between scenarios in one run.
- The node binds port 0 itself and hands the bound address to the driver through env (`node.rs:534-537`), so there is no bind, close and rebind.
- `--scenario` filters that match nothing exit 2. A filter list where some patterns match nothing silently plays fewer, but CI passes no filter.

### [NOTE] Object patterns are subset matches by design; the scenarios use the strict operators where it matters
`pattern.rs:514-530` ignores fields a pattern does not name. `frames.rs:49-52` emits defaults, so `idempotency_key: ''` (not `$absent`) is used and is strict. Arrays are exact-length (`pattern.rs:532-549`), so `reports: [{$any}, X]` is strict.

The looser spots are deliberate and documented:
- `counted: {refused: {$one_of: [1, 2]}}` (ADR 0922).
- `cancel: {reason: {$any: true}}` in `a_sender_dropped_unclosed…`.
- `a_node_that_drops_every_connection…` not asserting `executed` (ADR 0924:22-23).

`$absent` also accepts `null` (`pattern.rs:412`), which is documented.

### [NOTE] Glossary and comments
- "server" appears only in the HTTP/2 sense: `node.rs:1` "an HTTP/2 server", `h2::server::handshake`, and `Rpc::server_type`. That is acceptable, though `server_type` could be `node_type` to match `client_type`.
- None of provider, worker, callee, broker, store or scatter appears in the area.
- There are no ADR, §, milestone or line-number references in code comments.

## Categories with nothing found
- Real-time sleeps used for ordering in the runner, node or Rust driver: none. Every `Duration` in the crate is either the clock's own arithmetic or a failure bound (`GRACE` 60 s, `--bound-seconds` 30 s). The exception is the 3 s selftest bound above, which also decides verdicts.
- Bind-0, close, then let a child rebind: none in the node.
- Shared state between scenarios: none.

## Could not check
- Nothing was run: no cargo, no runner and no scenario plays. The h2 interleaving finding is derived from reading `reading_request` and the h2 0.4.21 source, not reproduced. The proposed red test is the way to confirm it.
- Whether any port re-arms the heartbeat on a written frame, which the heartbeat `asleep` steps depend on. That lives in the TS and Python SDK runtimes, outside this area.
- The TS and Python driver implementations of `asleep`, `advance` and unknown commands: I only grepped their clocks.
- ADRs 0926–0929 and 1045 are not present at this tip.

**Read in full:** `src/main.rs`, `runner.rs`, `scenario.rs`, `driver.rs`, `manual_clock.rs`, `manual_clock_test.rs`, `frames.rs`, `tests/selftest.rs`, `tests/shipped_scenarios.rs`, `tests/load.rs`, `sdks/conformance/PROTOCOL.md`, `vocabulary.md`, all `selftest/failing/*.yaml`, `selftest_absence.yaml`, `selftest_closed_listener.yaml`, ADR 0921, ADR 0922; and the scenarios `three_missed_keepalives…`, `a_stream_that_is_silent…`, `resubmission_of_a_call_keyed_by_its_request…`, `resubmission_…_is_none`, `a_node_that_drops_every_connection…`, `a_sender_dropped_unclosed…`, `a_node_that_is_not_listening…`.

**Read in part:** `node.rs` (lines 40-880, which includes the reader, the end state, the listener and connection handling), `node_test.rs` (1-270, 479-560), `pattern.rs` (the header and the matcher, 405-554), `rust_driver.rs` (540-619), `selftest_driver.rs` (header and dispatch), `README.md` (1-160), ADR 0920 (Consequences), ADR 0924 (grep), `justfile` recipe, CI job, `runtime_range_test.rs` (195-241), the Python and TS vector tests (headers), `M9-STATE.md:1030-1209` and `.brief/assembly-notes.md:120-149, 340-389` (claims only).

**Skimmed or grepped:** all 125 scenarios (asleep and end shapes, operators, `wait: false`/`completes` pairing, `ms: 0`), `sdks/ts/conformance/src/clock.ts`, `sdks/python/conformance/conformance_driver/clock.py`, h2 0.4.21 `state.rs` and `recv.rs`.

**Not read:** `grpc.rs`, `junit.rs`, `names.rs`, `rpc.rs`, `selection.rs` and their tests; `raw_client.rs`; `pattern_test.rs`; `scenario_test.rs`; the rest of `rust_driver.rs`.
