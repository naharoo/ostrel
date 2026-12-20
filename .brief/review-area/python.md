# M9 review: Python SDK (`sdks/python/`, ADRs 0980–0997)

Worktree `ostrel-wt/m9`, tip `251843db7`. Read-only review: nothing was run except greps, `git` commands, and one `python3 -I` AST scan of the tests. I did not run `ready.sh`, pytest or the conformance runner.

## Findings, most important first

### [MUST] The conformance clock counts a cancelled timer as "began since advance", so the Python driver has the same `asleep` race 9d found in Java
- `sdks/python/conformance/conformance_driver/clock.py:133-134` increments `_began` and `_began_since_advance` when a timer is first polled.
- If the timer is then cancelled, `await woken` (`:142`) raises. The `finally` (`:143-146`) takes the timer out of `_asleep` and `_woken`, but `_ended` (`:147`) is never incremented and `_began_since_advance` is never decremented.
- `settled()` (`:85-87`) completes on `self._began_since_advance[wait] >= count and asleep == 0`. A cancelled timer (a "phantom") therefore satisfies `asleep` exactly the way 9d described.
- The SDK makes phantoms all the time. `Time.timeout` cancels its sleep whenever the awaited thing wins (`src/ostrel/timing.py:146,154-156`), and `Conversation` reads every frame through `timeout(waits.KEEPALIVE_SILENCE, …)` (`src/ostrel/conversation.py:215`). `_run_until_deadline` cancels its `HANDLER_DEADLINE` sleeper (`src/ostrel/responder/attempts.py:156,163`).
- The driver has the concurrency that exposes the race. Every line becomes its own task as soon as it is read (`conformance_driver/__main__.py:46`), so `asleep` runs while `result` is still at the `sleep(0)` yield of `Time.timeout` (`timing.py:144`).
- Concrete case: in `sdks/conformance/scenarios/caller/three_missed_keepalives_break_the_stream_and_the_call_is_re_attached.yaml:19-23`:
  1. The `sdk-keepalive-silence` timer used while reading `Accepted` during `start` is cancelled when the frame arrives.
  2. That phantom answers `asleep` (`:20`) before `result` arms its own silence timer.
  3. `advance 14999` (`:23`) can then land before that timer exists.
- Python passes only because the runner's pipe round trip usually gives the `result` task time to arm its timer. So the 125/125 Python figure is not evidence that the race is absent, the same conclusion 9d reached for TS.
- The `waits` answer (`:100-102`) also reports phantoms under `began`.
- Not reproduced, because I could not run the driver.
- What I'd do: decrement `_began_since_advance` when a timer is dropped (the "root" fix 9d proposed, which affects all ports). Or add the `began: n` primitive and use it in the racy scenarios. Unit-test both (see the driver-tests finding below). Until then, attach the same caveat to the Python 125 that the TS 125 carries.

### [MUST] `began: n` is not implemented, and the driver silently ignores arguments it does not know
- `driver.py:132-135` reads only `wait` and `count` for `asleep`; nothing in `conformance_driver/` mentions `began` apart from the clock counters.
- `sdks/conformance/PROTOCOL.md:34` at this tip also has no `began` argument. The "TS/Python `began: n` driver lines" that M9-STATE marks as owed by assembly are not on `wp/m9`.
- Because unknown keys are dropped rather than refused, a scenario that adds `began: 2` would run under the old, racy semantics on Python and pass by speed, not fail loudly. The same applies to `count`: it is taken raw with `command.get("count", 1)` and never validated, unlike `whole_milliseconds`.
- What I'd do: implement `began` when the protocol gains it. Make every command refuse an argument it does not know (`refusal("argument", …)`) and validate `count` as a positive integer.

### [SHOULD] The conformance driver has almost no unit tests, so everything except clock arithmetic is checked only by the 125 scenarios
- `tests/test_conformance_clock.py` has 4 tests, all about `advance` arithmetic and the wall clock.
- Nothing tests:
  - `settled`'s second clause;
  - that `advance` waits for woken timers to end or be dropped (`clock.py:79`);
  - that a timer due at its first poll begins and ends without being asleep (`:135`);
  - that a cancelled timer is not counted as `ended`;
  - `advance(ms: 0)`.
- `advance(0)` does work. `whole_milliseconds` accepts 0 (`raw.py:65`). `advance` clears `_began_since_advance`, wakes nothing, and `_until` returns without yielding because `woken` is empty (`clock.py:78-79`). But no scenario and no test uses it.
- Other things nothing checks:
  - The driver is outside coverage: `[tool.coverage.run] source = ["ostrel"]` (`pyproject.toml:64`).
  - A line that is not JSON is dropped with no answer (`__main__.py:39-40`), so the runner hangs until its own timeout instead of seeing an error.
  - A JSON line that is not an object crashes the read loop (`command.get` on a list).
- What I'd do: add tests for each item, answer a malformed line with an error, and bring `conformance/` under coverage or a stated exception.

### [SHOULD] `test_a_call_whose_timeout_passes_before_a_node_takes_it_is_a_deadline_failure` cannot catch a deadline that fires early
- `tests/test_resubmission.py:366-367`:
  ```
  wired.clock.advance(1.5)
  assert not calling.done()
  ```
- `ManualTime.advance` is synchronous: it sets `woken` futures and returns without letting any task run (`tests/support/manual_time.py:48-53`). So `calling.done()` is always `False` on the next line, whatever the SDK does.
- Breaking change this would miss: in `client.py:498`, change `self._gateway.time.timeout(waits.CALL_DEADLINE, left, submitting)` to `left / 2`. The timer is woken at 1.5, the assertion still passes, and the call ends `DEADLINE_EXCEEDED` after the next advance, so the test passes.
- `CALL_DEADLINE` appears in no other test (`grep CALL_DEADLINE tests` gives only this one and `test_waits.py`).
- Contrast: `test_resubmission.py:311` and `test_conversation.py:313` follow the same move with `asleep(...) == 1`, which is a real check because `advance` sets `woken` synchronously.
- What I'd do: assert `wired.clock.asleep(waits.CALL_DEADLINE) == 1` after `advance(1.5)`, and drop the vacuous `done()` checks at `:312`, `:367` and `test_conversation.py:312`.

### [SHOULD] `check-coverage.py` passes an empty or stale `coverage.xml`
- `scripts/check-coverage.py:18-29` loops over `<class>` elements and prints "every file is fully covered" when none falls below 100%. A report with zero classes passes, for example if `source` stops matching or the package is measured under another name.
- The script does not check that the XML is fresh or that it lists every package file.
- Inside `ready.sh` a stale file is unlikely: pytest rewrites `coverage.xml` at session end (`ready.sh:14`), and `set -eu` stops before the check if pytest fails.
- Any other invocation reads whatever `coverage.xml` is in the current directory. A stale one is still sitting in the worktree, ignored by git, dated 20 Dec 12:52.
- That is the most plausible explanation of the earlier "passed while `session.py` showed 84%". It is not proven, but it is the only path I found.
- I checked the current XML: it has 66 classes, which equals the 66 `.py` files under `src/ostrel` minus the omitted wire modules, all at 1/1.
- Precision is not a concern: rates are written as `%.4g`, so a file would need about 20,000 lines before one missed line rounds to "1".
- `check-coverage.py` has no test of its own, and mypy does not check `scripts/` (`pyproject.toml:75`).
- What I'd do:
  - `rm -f coverage.xml` before pytest in `ready.sh`;
  - fail when there are zero classes, or when the class filenames differ from `src/ostrel/**/*.py` minus `omit`;
  - add a small self-test (empty XML fails, a file at 99% fails, a missing file fails).

### [SHOULD] `check-licenses-test.sh` would not notice the classic PSF licence moving into the shipped list, and its failure cases match only a package name
- `scripts/check-licenses-test.sh:83-93` has four cases. None ships `psf-lib`, so this change to `check-licenses.sh:15-16` survives: moving `Python Software Foundation License` from `test_only` into `permissive`. ADR 0994 says only `PSF-2.0` ships.
- The negative cases accept any exit-1 output that contains `mpl-lib` or `gpl-lib` (`:72-80`). A `pip install` failure that names the fixture package would also pass. The match is not tied to the pip-licenses refusal itself, the line that says the licence "not in allow-only licenses was found for package …"; I am going from memory of pip-licenses 5.x, so verify the exact text.
- Removing `--allow-only`, or dropping the `testkit` check, is caught (`permissive_everywhere` and `gpl_in_the_extra` respectively).
- What I'd do: add a `psf_that_ships` case expecting exit 1, and match the pip-licenses refusal line together with the package name.

### [SHOULD] The interrupt test's name says the call is cancelled, but the body only checks that the interrupt is raised
- `tests/test_sync.py:380-398`: the scenario accepts the call and returns, and the test asserts only `pytest.raises(KeyboardInterrupt)`. Nothing observes a cancel or `RST_STREAM` on the node side.
- The interrupt path in `_Running.wait` (`sync.py:105-111`) calls `self.cancel()` and then waits for the outcome.
- A change that settled the outcome without cancelling the task (for example, setting `CancelledError` on `_outcome` directly) would pass while the call kept running on the private loop.
- What I'd do: have the scenario assert that the stream was cancelled or reset (the helpers in `support.streams` already read `sent_cancel`), or rename the test.

### [SHOULD] Several waits in the blocking-API tests have no bound, so a regression hangs CI until the 30-minute job timeout
- Each of these blocks forever if the SDK misbehaves:
  - `tests/test_sync.py:396` (`client.call`), `:422` (`ready.wait()`), `:444` (`serve.run()`) and `:465`;
  - `tests/support/threaded_node.py:76` (`self._thread.join()`);
  - `tests/testkit/test_control.py:146`.
- There is no `pytest-timeout` in `dev` (`pyproject.toml:38-47`). `ready-python` has `timeout-minutes: 30` (`.github/workflows/ci.yml:248`).
- The deterministic-tests skill requires every wait to be bounded and to name what it waited for.
- What I'd do: run the blocking call on a helper thread joined with `SCENARIO_GRACE` and fail with a name, give `join` the grace, or add `pytest-timeout` as a backstop (that needs the maintainer's approval as a dependency).

### [SHOULD] `ostrel.sync` after `os.fork` hangs forever, and an unclosed client leaks a thread
- `_Loop` (`sync.py:130-145`) keeps a loop whose thread does not exist in a forked child. Any method called on an inherited client then does `call_soon_threadsafe` into a loop that nothing runs, and `_outcome.result()` (`:104`) never returns. There is no `os.register_at_fork` and no PID check.
- ADR 0996 (`docs/adr/0996-…md:31`) says only that use after fork "was not exercised".
- An unclosed `sync.Ostrel` keeps its daemon thread, loop and connection until the interpreter exits. There is no `weakref.finalize` or `__del__` warning.
- Smaller points:
  - `run` turns every `concurrent.futures.CancelledError` into `ClosedError` (`:161-162`), including a coroutine cancelled for a reason other than closing.
  - On an interrupt, `graceful()` → `Serve.stop` → `_Loop.signal` can raise `ClosedError` inside `except KeyboardInterrupt` (`:105-109`), replacing the interrupt.
- What I'd do: record the PID in `_Loop` and raise a typed error (for example `ForkedError`) in a child; say so in ADR 0996; add a test for each.

### [SHOULD] `expecting: bool` is a flag argument
- `src/ostrel/client.py:274,289` (public `attach` and `attach_branches`), `:326` (`# noqa: FBT001` on `_attached`), and `sync.py:350,361`.
- AGENTS.md rule 4 says "no flag arguments". Rust uses two methods instead, `attach` and `attach_expecting` (`crates/ostrel-sdk/src/client.rs:590,602`).
- What I'd do: follow Rust (`attach` and `attach_expecting`, or an `expected_op: str | None` keyword), or record the divergence in an ADR.

### [NOTE] Code comments and docstrings cite ADR numbers
- `tests/test_matrix_signals.py:1` ("ADR 1041 says…"), `fixtures/matrix/__init__.py:3` (ADR 1041), `fixtures/matrix/refusal.py:5` (ADR 1043), and `scripts/build-fixtures.sh:3` (ADR 1042).
- AGENTS.md rule 5 forbids ephemeral references in comments.
- What I'd do: refer to the matrix's stable names instead.

### [NOTE] The second-SIGTERM test's comment claims an ordering that no condition guarantees
- `tests/test_matrix_signals.py:156-157` says the second signal's callback "ran before the drain was answered".
- `loop.add_signal_handler` callbacks run once the loop reads its self-pipe. `node.send(s.drained())` follows `raise_signal` immediately. In practice the callback runs first: it is one loop step, while ending `run_until` takes several, and the `async with` exit adds more. But that is scheduling depth, not a condition.
- If the callback ran after `set_exception_handler(None)` (`:85`), the mutation "complete the stop twice" would go to the default handler and `reported == []` would pass.
- The fallback `SIGTERM` handler is restored correctly (`:77-89`), so the handler does not leak between tests.
- What I'd do: reword the comment as a reading, or put a condition on it. For example, wrap `stopping` so the test can observe a second `stop()` call.

### [NOTE] `check-wheel.sh` uses GNU `sed -i`, so `ready.sh` fails on macOS
- `scripts/check-wheel.sh:59,62`.
- It fails loudly (BSD `sed -i` takes the script as a backup suffix), so it is not a false pass.
- The wheel proof itself cannot pass vacuously in the cases I checked:
  - if the `sed` pattern stops matching, `fails_naming` reports "the proof passed" and exits 1;
  - `names_the_stub_reads` matches the stub's `import ostrel as _sdk` (26 names);
  - `installed_package` rejects a source-tree import.
- The wire gate (`scripts/generate-wire.sh --check`) compares all four modules and `wire.sha256` byte for byte, and fails when `protoc` is missing or not 28.3. I found no path where it passes while a module is stale.
- It does not notice an extra generated file that no longer belongs, which is harmless today.

### [NOTE] Smaller notes
- **Deselected tests:** the 7 deselected tests are exactly the 7 in `tests/examples/test_orders_caller.py`. The marker is added by `tests/examples/conftest.py:30-34`. They run in CI as `example-tests-python` with `CI=true` (`ci.yml:278-299`), so a node that cannot start fails rather than skips, and `-m example` selecting 0 tests exits 5. Nothing else is skipped or excluded: there are no `pragma: no cover`, no `skip` or `xfail` in unit tests, and no rerun, repeat or flaky plugins. `omit` covers only the generated wire modules.
- **Python versions:** classifiers claim 3.12 (`pyproject.toml:21`), but CI runs only 3.11 (`ci.yml:252`).
- **Stale ADR:** ADR 0989's "Until the responder side of the SDK exists…" is out of date.
- **`assert` in product code:** `assert` is used for invariants in shipped code (`client.py:90,337,523`, `handle.py:218`) and is removed under `python -O`.
- **Shared state:** no bind-0-close-rebind ports (the testkit reads the port the node bound, `testkit/_process.py:129`), no environment variables changed by tests, and no global OpenTelemetry provider set.

## Category results
- **Checks that cannot fail:** the conformance-clock `asleep` race, `test_resubmission.py:367`, `check-coverage.py` on an empty or stale XML, the gaps in the licence test, and the name of the SIGINT test. No `pytest.raises(Exception)` that matters: the one at `test_streaming_server.py:52` returns the exception and every caller asserts its type and fields. An AST scan found asserts inside nested functions only in `test_sync.py` scenarios, which surface through `scene.result(...)` (`threaded_node.py:99-109`), plus `:388` (a thread whose failure becomes an unhandled-thread warning, which is an error under `filterwarnings=error`).
- **Determinism:** `bounded` is a failure bound and `eventually` waits on a condition. The remaining issues are the unbounded waits, the signal-ordering comment and the driver race above. Product timeouts in tests use the manual clock, not real time.
- **Repo rules:** the flag argument and the ADR numbers in comments. On banned synonyms, only "server frame" (the proto name `InvokeServerFrame`) and the example identity "billing-worker" appear; both are acceptable.

## Could not check
- **Rust parity, by area.**
  - I compared the interruption → (code, executed) table (`outcome.py:375-421` against `crates/ostrel-sdk/src/outcome.rs:252-318`) and keyed resubmission (`client.py:435-514` against `client.rs:380-460`). Both agree, including never-written → `NO` and the order of `last_break`.
  - The frame-kind violation table is pinned by `test_client.py:143-166`.
  - I did **not** check trace, baggage or tracestate rules and their declared divergences (ADR 0993), cancel decoding, the refusal surface beyond ADR 0997's text, resending stream items with their original bytes, or metadata and op ordering on the wire.
- Nothing was run (pytest, `ready.sh`, conformance), so the race is shown by reading code, not reproduced.
- **Files read in full:** `sync.py`, conformance `clock.py`, `driver.py`, `raw.py`, `__main__.py`, `check-coverage.py`, `check-licenses.sh`, `check-licenses-test.sh`, `check-wheel.sh`, `wheel_proof.py`, `generate-wire.sh`, `ready.sh`, `pyproject.toml`, `fixtures/matrix/signals.py`, `tests/test_matrix_signals.py`, `tests/test_conformance_clock.py`, `tests/support/{manual_time,aio,threaded_node}.py`, `tests/examples/conftest.py`, `scripts/example-tests.sh`.
- **Partly read:** `client.py` (lines 270-530), `timing.py` (125-197), `outcome.py` (286-485), `responder/attempts.py` (100-429), `test_sync.py` (1-90, 300-478), `test_resubmission.py` (330-460), `test_conversation.py` (290-324), `test_client.py` (140-167), parts of `test_streaming_server.py` and `testkit/test_process.py`, the Decision sections of ADRs 0989, 0994, 0995 and 0997, and ADR 0996 by grep.
- **Not read:** the rest of `src/ostrel` (responder session, streaming, propagation, transport, pool, token), `serving.py`, `calls.py` and `streams.py` of the driver, the matrix caller, responder and refusal, the testkit container and control, and most test files.
