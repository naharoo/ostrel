---
name: Deterministic tests
metadata:
  internal: true
description: Rules for writing tests that cannot fail intermittently. Use BEFORE writing, changing or reviewing any test in this repository (unit, integration, conformance, end-to-end), when adding a test helper, harness seam or fixture, when a test waits for something, starts a process, binds a port, writes a file, reads a clock, reads logs or output, uses randomness, or involves two actors that could run in either order, and whenever a test fails once and passes on a rerun (flaky, intermittent, racy, timing-dependent, "works on my machine", fails only in CI or under load).
---

# Deterministic tests

A test in this repository has one outcome on every run, on every machine, at every load, in any order and
beside any other test. A test that can fail without a defect, or pass with one, is a bug, and the
maintainer tolerates none. Retries are disabled in the runner and stay disabled.

Read [`docs/TESTING.md`](../../../docs/TESTING.md) first. This skill adds one question to ask of every line
of a test:

> **What makes this true on a machine ten times slower, with fifty other test processes running?**

If the answer is "it is usually fast enough", "the other thing usually finishes first", or "that port is
usually free", the test is intermittent. Rewrite it until the answer is a fact the test itself established.

## 1. Order on conditions, never on time

Everything a test waits for is a **condition it can observe**, with a bound that only decides how long a
failure takes to be reported.

| Never | Instead |
|---|---|
| `sleep(d)` then assert | await the condition: `until("…", …)` / `bounded("…", GRACE, …)` in `ostrel-e2e`, a channel, a `Notify`, a log line, a counter |
| "wait long enough for X to have happened" | observe X: the frame it sent, the record it wrote, the counter it moved |
| a loop that retries the assertion | one wait on the condition, then one assertion |
| a timeout as part of the expected behaviour | an injected clock moved by the test (below) |
| a bigger timeout because CI is slow | the bound was never the problem: find what the test did not wait for |

A timeout in a test is legitimate in exactly one role: the bound after which a wait gives up and **fails,
saying what it last saw**. It is generous (the suite's `GRACE`), named, and never tuned. No unbounded loop:
a wait that can hang is a test that hangs CI.

A real-time quantity may appear in a test only as a failure bound: exceeding it fails the test with a message
saying what was waited for, and it is never shorter than the harness's own failure bound (`GRACE`) for the same
step. A real-time quantity that silently changes what the system under test does (a 2 s command timeout, a 12 s
token, a 20 s call deadline) inside a step whose failure bound is longer is a defect: move it onto an injected
clock or out of reach (at least 10 times the longest failure bound of the scenario). A negative is never
concluded from elapsed real time.

A failure bound is measured on real time even in a paused-time test, because paused time does not advance
while a task spins: a `tokio::time::timeout` inside `start_paused` never fires on a task that never yields, so
bound such a wait with a thread or `std::time` outside the paused clock.

## 2. Time is injected

- Logic under test reads the `Clock` port. Tests use `ManualClock` or tokio's paused time
  (`#[tokio::test(start_paused = true)]`) and **advance** it. End-to-end scenarios use
  `ConfigOptions::manual_clock` and `Cluster::advance_clock`.
- Never assert on real elapsed time: no `elapsed() < x`, no "took at least", no "arrived within a second".
  A rate, a window, a backoff, a deadline or a grace period is asserted on the injected clock, at the level
  that owns the clock. If a higher level cannot move the clock, it asserts what holds whatever the timing
  (order, final state, counts) and leaves the exact timing to the level that can.
- Never mix clocks in one assertion: a real-time watchdog thread inside a paused-time test, or a wall-clock
  duration compared with Backend time.
- A scenario that must run on real time (a token the SDK renews on the wall clock) takes its durations from
  the protocol's own worst case and makes every later step wait on a condition.
- A manual clock that also flows with real time is still real time between two advances: do not order two
  events by the gap between them.

## 3. A negative is read only after the opposite had its chance

"Nothing was sent", "no second execution", "not before the deadline", "the declining caller got no frame"
all pass trivially if the test looks too early. Before asserting an absence, **establish a later event that
could only follow the thing whose absence you assert**:

- send a marker after the action and assert the marker is the *next* thing read;
- make the stream under test provably wake and read (a keepalive followed by a read, an answered frame);
- have a second, capable observer on the same node receive the thing first;
- complete a second operation that would have triggered the behaviour, then read.

Never "wait 200 ms and see that nothing arrived". If no later event can be constructed at this level,
pin the negative at the level where one can (usually the unit level, with a fake that records every call
and an assertion on the exact list of calls).

## 4. Two actors, one order

When two processes, tasks, nodes, connections or responders can act in either order, the test must not
depend on which wins.

- **Make the order a fact**: gate one actor (a held responder, a fake whose call blocks on a channel the
  test releases, a hook between two Backend calls) and release it when the other has been observed.
- **Or assert only what holds in every order**: the set and not the sequence, the total and not who took
  what, "exactly one of the two was throttled".
- Never assume: the first message sent is the first applied; a notification arrives before the next poll;
  an async reader has read what a process wrote before it exited; a spawned task has run; a `drop` has
  closed the socket on the other side; pub/sub delivered; a heartbeat landed within an interval.
- A race the product must win (a claim in flight when `Drain` is read, a decision landing between two
  reads) is tested by **holding it open** with a gate at exactly that point and driving each side of it,
  one test per ordering. A test that merely runs both and usually sees one ordering proves nothing.
- Two parallel requests to count "exactly N admitted": send them together and read the counters once every
  request has an answer and every admitted one is counted as ended.

## 5. Nothing is shared, nothing is guessed

Every test owns everything it touches, and learns addresses instead of predicting them.

- **Ports**: bind `127.0.0.1:0` and read the port back from the thing that bound it (a node logs
  `this node bound a port`; the harness reads it with `Ports::bound_in`). Never bind a port, release it and
  hand the number to someone else: another process takes it in between. A port a test needs to be
  *unavailable* is held by a listener the test keeps for its whole length. "A port nobody listens on" is
  built by construction (a listener that is held, or closed in a way nobody else can reuse), not by
  releasing one and hoping.
- **Files and directories**: unique per test invocation (the test's name plus the process id, or a temp
  dir). Never a fixed name in a shared directory (`CARGO_TARGET_TMPDIR`, `/tmp`): two test processes, two
  worktrees or a rerun collide.
- **Backend state**: its own key prefix, cluster name, container or in-memory instance per test. No test
  reads what another wrote; no test depends on running before or after another.
- **Process-wide state**: environment variables, the current directory, signal handlers, global statics
  and installed loggers are shared by every test of the binary. Do not set them in a test; pass values in.
- **Names and ids**: generated per test, never a constant two tests could both use against one Backend.

## 6. Readiness and endings are signals, not guesses

- A started process is ready when it **says** so (the `this node is ready` line, `/readyz` answering 200
  for a node whose 200 means every port is bound), never at the first answer of any kind (it may be a 503),
  never after a delay.
- Start waits are "ready **or exited**, whichever first", and an exit reports the process's whole output.
- After a process exits, its output is complete only when its readers reached end-of-stream: await the
  readers, then read. Never snapshot collected output at the moment the exit is noticed.
- Prefer state to logs: read a counter, a record, a frame or a responder's call log. Assert on a log line
  only when the line *is* the behaviour, and then read it as a condition (wait for the line), never as a
  snapshot.
- Signals: a test that sends `SIGTERM` waits for the process to say it listens for it.
- Cleanup is part of the test: a child process is killed on drop, a container is removed, a listener is
  closed, also when the test fails.

## 7. No hidden nondeterminism

- **Randomness** is seeded, and a property test's failing seed is reproducible. Jitter and random choice
  in production code sit behind a draw the test fixes.
- **Iteration order**: never rely on `HashMap`/`HashSet` order, directory listing order, the order of
  results from a set, or the order of parallel completions. Sort, or compare as sets, unless the order is
  the behaviour, and then build the input so a wrong order is visible (never an input whose correct order
  is also alphabetical).
- **Generated values**: ids, timestamps and hashes are compared by what determines them, not by a value
  captured from a previous run.
- **Environment**: no dependence on locale, time zone, host name, network access beyond what the test
  starts, CPU count, or the number of test threads. A test passes at `--test-threads 1` and at 64.
- **External services**: containers are started by the test (`testcontainers`); a missing Docker daemon
  fails the test, it never skips; nothing outside the machine is contacted.

## 8. A double behaves like the real thing

A fake that answers instantly hides every interleaving the real dependency has.

- A fake Backend, clock, issuer or peer models the real one where tests depend on it, with its own test,
  and offers **gates**: hold a call, fail the next call, lose an answer after applying it, deliver late.
- Each `await` on an external call in production code is a point where something else can happen. For
  each: one test with the call held and the competing event delivered meanwhile; one with the call failing;
  one with its answer lost and the call repeated.
- Where the real dependency orders things differently from the fake (Redis orders group members by lease
  expiry, memory by name), the test does not depend on the fake's order.

## 9. A test must be able to fail

Determinism includes failing every time the behaviour is missing.

- Before trusting a new test, break the production line it is about (locally, never committed) and watch
  it fail. A test that still passes is not testing that line: say what it does test, or fix it.
- In an integration scenario, configure every *other* mechanism that could produce the same end out of
  reach (a poll interval of minutes when the test is about the notification; a retry budget of one when it
  is about redelivery), so the scenario passes only by the behaviour in its name.
- Assert exact values. "Either answer is fine", a range, `is_ok()` or a tolerance in an assertion is
  usually a race being accommodated: find it and remove it.

## 10. When a test fails once and passes on a rerun

That is a defect report, most often against the product, not the test.

1. **Keep the evidence**: the full output of the failing run goes to a file before anything else. Never
   delete it; never rerun first.
2. **Do not rerun until green**, do not raise a timeout, do not add a retry, a sleep, a margin, a
   `--test-threads` change, a CI change, or an `#[ignore]`.
3. **Find the mechanism by reading**: which two things happened in an order the test did not establish?
   Which resource did the test not own? Which clock? Repetition (a stress loop) is a way to collect
   evidence, not a diagnosis; zero failures in N rounds proves nothing.
4. **Reproduce it deterministically**: a test that forces the bad ordering with a gate and fails every
   time. Commit it failing, with the output in the commit body.
5. **Fix the cause.** If the product allowed the bad ordering (a handler installed late, a lease left
   behind, an attempt dropped in a window), fix the product. If the test assumed an order, make the order a
   fact (sections 1 to 6).
6. **Sweep for the family**: grep the repository for the same pattern and close every instance in the same
   change.
7. An unexplained intermittent failure is never left behind and never called pre-existing: it is reported
   plainly with its evidence until it is closed.

## Before you commit a test: the checklist

- [ ] No `sleep` and no retry loop; every wait names a condition, has a bound, and reports what it last saw.
- [ ] No assertion on real elapsed time; every duration that matters is on an injected clock.
- [ ] Every "nothing / never / not before" is read after an event that proves the opposite had its chance.
- [ ] For every pair of actors: the order is forced by a gate, or the assertion holds in both orders.
- [ ] Ports come from port zero and are read back; files, prefixes, names and ids are unique to this test;
      no process-wide state is set.
- [ ] Readiness is the component's own signal; output is read after end-of-stream; state is preferred to logs.
- [ ] Randomness is seeded; no reliance on map order, completion order or an accidental sort.
- [ ] Each external `await` in the code under test has a held, a failing and a lost-answer test.
- [ ] The test fails when its production line is broken, and no other mechanism can make it pass.
- [ ] It passes alone, in the whole suite, at one thread and at many, and twenty times in a row; if you
      ran it in a loop, that was to look for evidence, not to earn confidence.

Search your diff before committing:

```sh
git diff --cached -U0 | grep -nE 'sleep\(|elapsed\(\)|Instant::now|SystemTime::now|thread_rng|rand::random|temp_dir\(\)|CARGO_TARGET_TMPDIR|set_var|bind\("[0-9.]+:[1-9]|\.port\(\)|retry|#\[ignore'
```

Every hit is either removed or is one of: a failure bound of a named wait, a clock injected into the code
under test, a port read back from a listener that stays bound.

## For reviewers

Derive the interleavings before reading the test: for each wait, what else could have run; for each
resource, who else could hold it; for each negative, what proved the opposite had its chance; for each
assertion, the production mutation it would not catch. List every `Duration` in the changed tests and say
what each bounds: a failure bound is fine, an ordering assumption is a finding. A finding of this kind is
never "unlikely": if a schedule exists that fails a correct build or passes a broken one, it is reported
and fixed.
