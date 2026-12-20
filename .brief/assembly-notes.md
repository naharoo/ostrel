# M9 assembly — notes for the PR description

> **Draft state.** Folded in so far: 9b, 9c, 9h (integration merge #1), the bug #8 work and the
> harness change done on `wp/m9` itself, and **9e** (merged at `32ee9ea92`). **Not yet folded: 9g
> (which carries 9f) and 9d**, both still running at the time of writing. Sections marked
> *(pending)* are placeholders naming what is owed, not claims.
>
> Everything below is either quoted from an artefact in the repository or stated as a reading. Where
> a claim is a reading rather than a measurement, it says so.

## Part 1 — assembly of 9b + 9c + 9h into wp/m9

- **M9 made a pre-existing test flaky, and assembly found it.**
  `ostrel-sdk transport::transport_test::a_keyed_call_whose_connection_the_peer_resets_at_open_is_submitted_again_every_time`
  asserted `executed` `Unknown` against a peer that accepts a connection and drops it at once. The test is
  byte-identical on master, where either side of that race answered `Unknown` because no sending was ever proven
  never written. ADR 0924 gave the one physical event two answers (`No` when the drop is seen during the HTTP/2
  handshake, `Unknown` when the header reached the socket first), and 9b re-pinned four older `UNKNOWN` tests to
  `NO` without noticing this one straddles the boundary. It failed once in the assembly gate and 5 times in 60
  runs on an idle container. Fixed by removing the unknowable assertion from that test alone, with both answers
  left pinned by the scripted-peer tests that make each certain; the resubmission claim its name makes is kept.
  Only this test is affected: `failed_sending()` is applied on the `Invoke` path alone, so the `Cancel` test over
  the same peer is deterministic.

- **The post-publication check could not fail at its first step.** `scripts/release/check-published.sh` ran each
  registry step as the condition of `until`, which suspends `set -e` for the step's whole body: a `cargo add`
  that could not find the crate fell through to a `cargo check` of a consumer with no dependencies, and the step
  printed `check-published: crates at 0.1.0 installs and loads`. Found by running it for real against the four
  registries (read-only, no credentials, nothing published). Fixed test-first, with
  `scripts/release/check-published-test.sh` (29 checks) in `just release-scripts`.
- **`just release-dry-run-image` needs a buildx builder of the docker-container driver.** The OCI exporter the
  script uses is not supported by the default `docker` driver; CI is fine because it makes one with
  `docker/setup-buildx-action`. The recipe comment now says so; locally `BUILDX_BUILDER` names one.
- **Broken relative links in `docs/` — recounted at assembly, and the earlier note is now out of date.**
  See "Broken documentation links" in Part 6: 14 on `master`, **16 on this tip**, the two new ones ours.
- **`sdks/python/scripts/check-licenses.sh:28` trips shellcheck SC1087** — recounted at assembly; see
  Part 6. The earlier reading of it as a harmless false positive is sharpened there.
- **M9-PLAN.md's standing flag list contradicts D5 as settled**: the flag says "D5 keeps `io.ostrel.options`
  deliberately, so Java packages and Maven coordinates differ", while D5 itself and the repository both have
  `io.github.naharoo.ostrel.options`. The repository is right; the flag line is stale and should not reach the
  PR description as written. (Orchestrator's file, not touched.)
- The spec layout never named `crates/ostrel-sdk-conformance`, though 9b's brief said it would; added at
  assembly beside `ostrel-sdk`.
- `ready-all` now includes `sdk-conformance rust` (ADR 0909 amended in place rather than taking a new ADR
  number, to avoid colliding with 9d/9e/9f/9g, which are still in flight).

## What assembly ran

| Check | Result |
|---|---|
| `just ready` on d6377d63 (cold) | green, 15,942 + 1,746 tests |
| `just sdk-conformance rust` ×3 | 125 played, 0 failed, each time |
| `just e2e` | green, 1,407 tests, 1,060 s, no testcontainers contention |
| `just dist` | both musl targets, static, 0.1.0 |
| image dry run (host, BUILDX_BUILDER) | green — amd64 + arm64 OCI archive, artefacts check passed |
| `check-published.sh` (tries=1) | fails as it must *after* the fix; found the vacuous pass before it |
| `just ready` on the final tip (warm) | see assembly-gate-final.log |

## Still not proven (unchanged by assembly)

- A registry accepting a publication; the names, namespaces, credentials and policy; the Central Portal calls;
  the PyPI trusted publisher; ghcr write permission. All first exercised by the maintainer's tag.
- CI itself: no job of this branch has run on GitHub.
- The Java, TypeScript and Python gates were green per package but are not re-run at assembly (no port has
  landed on wp/m9 yet; 9d, 9e, 9f and 9g are still in flight).

## Bug #8 — the Welcome a node owes its session (PR description material)

Found by 9e while building the TypeScript responder, not by any Rust test. A node, or a proxy in
front of one, that accepts the Session rpc and then sends no Welcome held the Rust responder for
ever: it served nothing and reported nothing. No later wait could find it, because the heartbeat's
interval and the lease are what the Welcome carries, and `SESSION_OPEN` ends at the response
headers; there is no HTTP/2 keepalive on the channel. The same wait was the only thing `carry`
awaited, so a responder parked there could not be shut down either: SIGTERM was not honoured.

The wait is now bounded by `bounds.session_open_cap` (10s, an existing bound — no new config key)
under `waits::SESSION_WELCOME`, ending `Broken::NoWelcome`, which reconnects through the backoff
every transient break uses: "the node opened the session and sent no Welcome within 10s", the
wording the TypeScript port uses for the same failure. A stop ends it as `Ended::Stopped`.

`Ended::Stopped` invents no policy: the loop opens again, each open bounded by `SESSION_OPEN` and
each session by the new Welcome bound, and ends at the drain deadline through `RECONNECT_DEADLINE`
— exactly how every `Broken::*` behaves during a drain. Consuming the stop before the Welcome is
not lossy: `exchange` drains from `shutdown.requested_at()`, which the arm sets when it fires.

The fix is correct because `Shutdown::requested()` is a one-shot: it consumes its signal, so later
reads pend for ever and the arm at `serve.rs:284` cannot be ready every time round. That property
is now pinned by `a_stop_is_delivered_once_and_every_later_read_of_it_waits_for_ever`.

### Every wait in the responder on something a node may never send

| Wait | Where | Bounded by |
|---|---|---|
| The session rpc's response headers | `serve.rs` open | `waits::SESSION_OPEN`, `session_open_bound` (2s → 10s) |
| An access token before an open | `hold_token` | `waits::TOKEN_REQUEST` / 10s in `transport.rs`; raced by the stop and `RECONNECT_DEADLINE` |
| The first Welcome | `session.rs` `first_frame` | `waits::SESSION_WELCOME` at `bounds.session_open_cap` (this fix; was unbounded) |
| Any later frame | `next_frame` in `exchange` | the `beat.tick()` arm: `now − last_heard` against `lease_ttl` → `Broken::Silent` |
| The Register being confirmed | gates the heartbeat and stream backlog | the same heartbeat: a node that welcomes and never acks is silent, so the lease ends the session |
| Room to write stream frames | `more_room` | one arm beside `beat.tick()`; `beat` writes through `try_send` → `Broken::Stalled` on a full queue |
| A token renewal | `fetched(&mut renewal)` | `TOKEN_REQUEST`; deliberately does not block serving |
| The node's closing status | `settle` | `waits::SESSION_SETTLE` |
| A drain completing | the `SESSION_DRAIN` arm | `Draining::next_due` per registration, plus `RECONNECT_DEADLINE` |
| A handler finishing | `attempts.finish_next()` | not a node wait; each handler runs under `run_until_deadline` |

Two waits are unbounded deliberately, and are named here rather than omitted:

- `Ready::await` waits for the first confirmed registration with no bound. Every session under it
  is bounded by the lease, so it is a retry loop and not a hang; the bound belongs to the
  application that awaits it, and it resolves `StoppedBeforeReady` if the responder stops first.
- A handler awaiting `Incoming::next()` from a caller that never sends. `run_until_deadline` tells
  a handler its deadline passed and never kills it; a handler that ignores cancellation holds its
  slot until the registration's drain timeout. That is the documented contract.

Nothing else in the responder is unbounded by accident.

### Reading a mutant's death

A mutant is dead only when an assertion says so by name. The sdk's test harness bounds a test by
60s of real time and panics, so an exit code cannot tell an assertion failure from a hang — and a
hang proves nothing observed the mutant. Both halves of this fix were pinned by reading the panic
text: "the responder stops did not end within 60s of real time" for the stop arm, "the wait for
the welcome asleep did not end within 60s of real time" for the bound.

## The conformance harness reads the end of a client's half as one fact (PR description material)

The node pushed a half-close and a reset into the same queue as the frames, and the `end:` step took
whichever was first, so the verdict followed whether the client's END_STREAM and RST_STREAM shared a
read: one read gave a reset (the reader's reset arm is biased first), two reads gave a half-close the
step took instead. A harness whose verdict is a function of TCP segmentation is a flake generator
aimed at every port, and it had already cost one abandon-race investigation.

The end is now state on the exchange, read through `until_ended`, which waits for the end the step
asks for. A bare reset passes in every arrival order; a client that half-closed first fails with
`the client half-closed, then reset (CODE)` in every run. The step reads the end before asking whether
a frame nothing looked at is still unread, which cannot race, because no frame can follow the end.

This is the maintainer's option B by a mechanism the proposal did not describe. Taken literally, B
retracts an already-queued half-close when a reset follows, which is order-independent only while that
entry is unread — a narrower window of the same defect; delaying the half-close instead would hang a
client that half-closes and never resets.

`just sdk-conformance rust`: 125 played, 0 failed. The Rust SDK sends a bare reset on the streams these
scenarios abandon — a fact the harness could not establish before and would now name.

---

## Part 2 — two product bugs in shipped Rust, found by the TypeScript package

These are **their own item in the PR description**, not a footnote of the TypeScript section. Both
are defects of `crates/ostrel-sdk`, the Rust SDK a user installs; both were found by someone writing
the TypeScript responder against `crates/ostrel-sdk/src/responder/session.rs`, and by no Rust test.
Nobody reading `sdks/ts` would find them, which is the whole argument for the cross-language work.

They were found by 9e, routed to the agent that owned `wp/m9`, and fixed there — **not in the
TypeScript branch**, which changed nothing under `crates/`. The fix is commit `a3d150960`
("fix(sdk): the Welcome a node owes its session is bounded, and a stop is answered while the
responder waits for it"), authored directly on `wp/m9`, on its own first-parent line, between the
red commit `a9033d877` and the lint and property-test commits `a5f306349` and `a0e474e4e`. It
belongs to no work package; that is why it arrived on the branch with no package to credit, and the
PR says so rather than leaving a reader to hunt for the owner of an unexplained commit.

### Both bugs confirmed against `master`, read at assembly

Read first-hand from `git show master:crates/ostrel-sdk/src/responder/session.rs`. On `master`,
`async fn carry` begins at line 402 and its first statement is, at line 409:

```rust
let welcomed = frames::first_welcome(next_frame(incoming).await?).map_err(violated)?;
```

- **Bug A, the Welcome hang.** `next_frame` polls the stream with no timeout and no bound. A node,
  or a proxy in front of one, that accepts the Session rpc, sends response headers and then sends no
  Welcome holds the responder there for ever: it serves nothing and reports nothing. Nothing later
  caps it, because the heartbeat interval and the lease are what the Welcome carries, and
  `SESSION_OPEN` ends at the response headers. The only cap on `master` is a proxy idle timeout or
  OS TCP keepalive. The symptom is a hang, not a loud failure.
- **Bug B, the missing shutdown arm in `carry`.** That `await` is also the only thing `carry` awaits
  before the exchange loop, and the stop signal is read *around* the opening of a session, not
  inside one. A responder parked on the Welcome therefore cannot be shut down at all: `SIGTERM` is
  not honoured and a drain cannot complete. A graceful-shutdown test against such a node would hang
  rather than fail.

`first_frame` does not exist at `master`: `git grep -n first_frame master -- crates/ostrel-sdk`
returns only three test names, none of them a function of that name. So neither bound nor stop arm
is present there, and both bugs are real on the released line.

### The fix, and the fact that it is tested

On this branch `carry` calls `self.first_frame(incoming, shutdown).await?`
(`crates/ostrel-sdk/src/responder/session.rs:418`), and `first_frame`
(`crates/ostrel-sdk/src/responder/session.rs:437-450`) is:

```rust
let within = self.gateway.bounds().session_open_cap;
let time = self.gateway.time().clone();
tokio::select! {
    biased;
    frame = time.timeout(waits::SESSION_WELCOME, within, next_frame(incoming)) => {
        frame.unwrap_or(Err(Ended::Broken(Broken::NoWelcome { within })))
    }
    () = shutdown.requested() => Err(Ended::Stopped),
}
```

9e reported that it had not run a test of the fix. **It is tested, and the tests ran.** Four tests
in `crates/ostrel-sdk/src/responder/session_test.rs` cover it, and all four are in the gate log
`.brief/bug8-ready2.log` as `PASS` lines of the same run (15,946 passed, 0 skipped, log complete to
`Done!`):

| Test | What it pins | Log line |
|---|---|---|
| `a_node_that_opens_a_session_and_sends_no_welcome_ends_it_at_the_bound_and_the_responder_reconnects` | the bound, the message, and that the responder reconnects | `PASS (15095/15946)` |
| `a_node_that_welcomes_a_nanosecond_before_the_bound_keeps_its_session` | the other side of the boundary | `PASS (15093/15946)` |
| `a_responder_waiting_for_a_welcome_that_is_asked_to_stop_stops_without_waiting_out_the_bound` | bug B alone: the stop is answered without the clock moving | `PASS (15096/15946)` |
| `a_stop_is_delivered_once_and_every_later_read_of_it_waits_for_ever` | the one-shot property the arm depends on | `PASS (15101/15946)` |

Each half is pinned alone, and each by a **named assertion**, never by a timeout: replacing the stop
arm with a future that never completes fails only the third test; removing the bound fails the first
three. The sdk test harness bounds a test by 60 s of real time and panics, so an exit code cannot
tell an assertion failure from a hang — the kills were read from the panic text, not the exit code.

### Does every other wait honour the stop? — checked at assembly, and the answer is yes

9e said it had not checked this. Read at assembly from
`crates/ostrel-sdk/src/responder/session.rs` and `serve.rs`:

- **The exchange loop has exactly one await point**, the `tokio::select!` at `session.rs:528-553`,
  and `() = shutdown.requested(), if live.draining.is_none() => {}` is one of its arms. So every
  wait in the exchange loop — the next frame, a handler finishing, the heartbeat tick, a token
  renewal, the progress and retry sleeps, the progress wake, room to write, the drain deadline — is
  raced against the stop **by construction**, not case by case. The arm is guarded off once draining
  has begun, which is correct: `Shutdown::requested()` is a one-shot, the stop is already consumed,
  and the drain then runs to `Draining::next_due` and `RECONNECT_DEADLINE`.
- **Outside that select, a session awaits two things.** `first_frame`, which this fix gave both a
  bound and a stop arm; and `settle` (`session.rs:207-211`), which runs only after `Ended::Drained`
  — i.e. after the stop was already honoured — and is bounded by `waits::SESSION_SETTLE`.
- **In `serve.rs`**, the open is an arm of a select whose other arm is `() = shutdown.requested() =>
  continue` (`serve.rs:277-284`), and that arm covers `hold_token` too, which runs inside the first
  arm; `pause`/`backoff` race the stop the same way (`serve.rs:417-419`).

Conclusion, stated as a reading of the code and not as a measurement: after this fix there is no
wait in the Rust responder on something a node may never send that a stop cannot interrupt.

### What `Ended::Stopped` does and does not mean

Correction to carry into the PR, because an earlier draft had it wrong: with attempts of an earlier
session still in flight the loop keeps **reopening** until the drain deadline — each open bounded by
`SESSION_OPEN`, each session by the new Welcome bound — exactly as any `Broken::*` behaves during a
drain. It is **bounded by time, not by a count**; "at most one further session" is false. Consuming
the stop before the Welcome is not lossy: `exchange` drains from `shutdown.requested_at()`, which
the arm sets when it fires.

### The sweep of every responder wait

(unchanged from the bug #8 work; reproduced in Part 1 above as "Every wait in the responder on
something a node may never send", including the two waits that are unbounded **deliberately** and
are named rather than omitted.)

---

## Part 3 — the TypeScript SDK (9e), merged at `32ee9ea92`

Merged into `wp/m9` with **no conflicts**: `wp/m9e` already carried `wp/m9`'s tip `61d135c61`, so the
merge was a fast-forward topology, recorded with `--no-ff` to keep the integration point visible.

Gates, as 9e read them: cold `just ready-ts` after `rm -rf node_modules coverage` — prettier, lint,
build, coverage, golden and licences all pass, **79 files, 1835/1835 tests, exit 0**, porcelain empty
before and after. All **125 conformance scenarios on the same tip**, in a log that opens with its own
tip and a `CHECK-DIST` line proving the wiring was in the build: 125 pass, 125 unique names, 0 fail —
**played once**, which at the rates measured in Part 4 is a weak bound and is read as one.

### Findings worth their own lines

- **Eleven tests across branches agreed with a wrong decoder.** `Cancel` returns
  `CancelResponse { CallStatus status = 1 }`; the TypeScript gateway decoded *every* reply as a bare
  `CallStatus`. Its own cancel tests passed, because the fake encoded the same wrong shape the SDK
  decoded. A hand-written fake only catches a misunderstanding it does not share. The sweep this
  produced — *for every request/response pair, check the fake is built from the `.proto`, not from
  what the SDK expects* — was run in Java and Python, and both came back clean. **But the boundary
  Java named is the right one: a fake built from the `.proto` still cannot catch a mistake about the
  proto's *meaning* — which frame a node sends first. Only the 125-scenario harness catches that,
  being written from the spec rather than from any SDK.** Both ports also drew the same remaining
  gap: the hand-built gRPC framing and status trailers, and the OAuth token endpoint, where no
  generated type stops a fake and the SDK sharing a wrong assumption.
- **A laxer parser is a bug too.** TypeScript's `isOpId` accepted `v0`, `v01`, `v1alpha0` and
  `v1beta01`, which Rust's `OpId::from_str` refuses — found only because an ordering audit forced a
  direct read of Rust's parser instead of trusting the existing check. A laxer parser silently sends
  an op id the node rejects at registration; a stricter one refuses ids Rust accepts. What must
  match Rust is the accept/reject boundary; identical error prose is a bonus.
- **A "declared divergence" was concealing a missing feature.** The already-ended broadcast attach
  returning a decision with no branches was written up as a divergence from Rust; reading Rust showed
  it delivers the branches in every case, so it was a defect. Fixing it surfaced
  `ProtocolViolation.acceptedAfterBranch`, which Rust had and TypeScript lacked — a gap that would
  have stayed hidden had the original behaviour been declared instead of fixed.
- **A false invariant written in the source misled a later reader.** The doc comment on
  `WireStream.chunks()` said a stream "does not close before" its body is read; a probe showed an
  empty-body response reaching `close` with no read at all. The comment was ours
  (`adb86b57b8`, 2026-12-19), and it is exactly what a helper reasoned from to call a mutant
  unobservable. It now states the *condition* (a response with a body does not close until the body
  is read; one with no body closes on its own after the trailers), the same claim was hunted through
  `connection.ts`, `gateway.ts` and `session-stream.ts`, and every caller of `chunks()`/`discard()`
  was checked: **no caller depends on the false half** — stated explicitly, because omitting it reads
  the same as not having looked.
  Of that file's falsifiable-behaviour comments, **seven are unverified and two only partly
  verified**. The ruling taken: a load-bearing claim stays and is labelled with the notes saying it
  is unproven; a mechanism note nothing depends on is **deleted, not labelled**, because keeping it
  with a disclaimer preserves the trap.
- **A redaction test needs a secret that appears nowhere else.** The test client's secret was equal
  to its client id, so the leak and the clean case looked identical.

### Scope and gaps 9e stated itself

- The scripted driver handlers (`sdks/ts/conformance/src/responder.ts` and the serve/ready/shutdown
  dispatch in `driver.ts`) have **no unit tests**; the 53 responder scenarios are their only tests.
  The framing for the PR: the driver is *test apparatus*, and the scenarios are a *differential check
  against the Rust reference*, which is the right instrument for apparatus — four implementations
  agreeing beats a unit test asserting the author's own belief. The caveat is **coarse
  localisation**: a failure says the pair disagreed, not which side is wrong.
- `node.ts` is at 96.66 % branch (line 128) and `raw-streams.ts` at 93.75 %, the latter three
  branches unreachable by construction with their reasons recorded; everything else 100 %.
- **Mutant O survives.** The honest wording is kept: "survives; killing it needs an interleaving the
  harness cannot force; the original does not depend on that interleaving". The probe sampled one
  side 200 times and never produced the other, so the 200 greens prove nothing about it. The
  original was then shown race-free **by reading the code**: `responded` resolves with a snapshot of
  the status fields taken when `response` fires, so later trailers cannot change the decision.
- The frame probe's log was deleted as scratch before its question was asked. Nothing is recorded
  from it; Rust's abandon frames were "not distinguishable" until the harness change in Part 4
  answered the question by running.
- A process slip: the red for `142f7dc92` ran on the working tree before the commit, so there is no
  separate red commit, and two of its three tests passed immediately because the code already
  handled those cases.

### Prediction misses, tallied

Five misses across six name-derived predictions (S4 counts twice): S5 predicted 3 kills and got 5;
M11 predicted equivalent and was killed; S4 predicted killed twice and survived both times (genuinely
equivalent — the redundant guard was **deleted** rather than written up); the helper's T predicted the
wrong tests; the helper's C predicted 4 kills and survived all 204. **The ratio is the finding**, and
the method changed as a result: list the tests that reach a mutated function before predicting.

---

## Part 4 — the conformance harness reads the end of a client's half as one fact

(see Part 1 for the mechanism and the result). One line worth keeping above the option choice: the
old verdict was **a function of TCP segmentation** — whether the client's `END_STREAM` and
`RST_STREAM` shared one read — so it was a flake generator aimed at every port, which would have been
diagnosed as "the Java SDK is flaky" by whichever port drew the short straw.

### A second, independent harness race — cross-port, found by Java, unfixed

Source: `m9d/.brief/harness-finding-asleep-race.md`, read at assembly. **Not a Java bug.**

`three_missed_keepalives_break_the_stream_and_the_call_is_re_attached` failed **4 of 20 plays alone
at load 0** in Java. The `asleep` rule's second clause — "once `count` began since the last `advance`
and none is asleep" — is satisfied by a **stale** timer: the `sdk-keepalive-silence` timer that the
read of `Accepted` armed and then **dropped** (cancelled, because the frame won) under the same name,
before the `result` command has armed the timer the scenario then advances. The clock counts a
cancelled timer as `began` and **never** as `ended`, so `began since advance` answers "how many timers
were ever created", while the rule reads it as "how many waits are outstanding". **Any cancelled timer
anywhere leaves a phantom.** Rust passes by speed, not by design: it reads lazily too.

**A second instance, at about 40 %.** 9d has since reproduced the same mechanism in
`a_stream_that_is_silent_for_three_intervals_before_accepted_ends_the_keyed_call_and_is_not_sent_again`,
where an `asleep` after a frame the *scenario sends* is satisfied by the stale timer before the real
one is armed. So it is **two scenarios, not one**, and the earlier "one scenario today, a pattern in
waiting" is superseded: the pattern has already arrived. The grep that found 44 `asleep` steps in 20
scenarios looked for the `command:result` shape; this second instance has a different shape, which is
why it was not in that list.

Consequences for the PR:

1. **No port's conformance result is evidence of absence here, and the rate is why.**
   Rust's 125/0, TypeScript's 125/125 and Python's 125/0 are **single runs each**. At a 40 % per-play
   failure rate, a single clean pass happens 60 % of the time; three in a row, 22 %; five, 8 %. 9d's own
   earlier full runs passed this scenario repeatedly, and that was sampling, not correctness — **the
   second time in this milestone a sequence of passes turned out to be a sample**. A race that fires
   two plays in five in one port and never in another is a timing difference, not a correctness
   difference.
2. **How many runs make a conformance result meaningful — stated, because the arithmetic is simple.**
   To see at least one failure with 95 % confidence at rate *p* takes ⌈ln 0.05 / ln(1−p)⌉ plays:
   **6 plays at 40 %, 14 at 20 %, 59 at 5 %.** Two things follow. First, the honest reading of *N*
   clean runs is an **upper bound on the rate** (N=1 bounds it at ~95 % only; N=6 bounds it at ~40 %),
   never a clearance — repetition **locates** a race and can never show its absence, and re-running to
   green is forbidden here regardless. Second, the cost of detection scales so badly at low rates that
   **sampling is not the instrument**: the clearance is the fix at the cause plus reading what each
   port's clock does, and the run count is only there to stop a single pass being read as proof.
   **The PR therefore states, per port, how many times the suite was played, not only that it passed.**
3. **The fix is being made in the shared scenario, and its cost is recorded.** 9d is adding a zero
   `advance` between the `send` and the `asleep` in that one scenario, and deliberately *not* in the two
   result-ack steps of the same syntactic shape, where it read the Java SDK's arming and showed the
   mechanism cannot occur. **ADR 1045 records what the workaround costs: a zero advance clears
   `began since advance` entirely, so it weakens the `asleep` assertion for everything before it.**
   That is the concrete argument for the root fix — cancellation decrementing `began since advance` as
   ending does — over the workaround. The root fix changes shared clock semantics and could hang a
   scenario nobody has played, so it stays a follow-up. Java's own driver-side fix, `FirstWait`, removes
   it for one driver only.
4. **The scenario is shared, so the other three ports owe a run against the diff** — Rust, TypeScript
   and Python. 9d will not run them; they are not its worktrees, and this falls to assembly.
   **`ms: 0` has never been used by any scenario**, so this is the first exercise of that path in every
   port. A port whose `advance` rejects or mishandles zero fails loudly rather than subtly, which is the
   good case. Rust's `advance` was already read as accepting zero and clearing unconditionally
   (`manual_clock.rs:93-97`), and Java's `ConformanceClock.advance` likewise; TypeScript's and Python's
   are **unread**, and reading them is part of this work rather than something the run alone settles.

---

## Part 5 — the process finding this milestone actually produced

**Sixteen instances of "a check that cannot fail."** It is the most useful thing M9 produced about how
agents verify, and it belongs in the PR description as one named pattern rather than sixteen
footnotes. The shapes it took, each observed at least once in this branch:

- A **mutation that never applied** (a stale search pattern, a string matching twice) and a **mutation
  that was never reverted** look identical to a mutation the tests caught. `git` does not work inside
  the build container, so a `git checkout` restore silently did nothing and a whole sweep ran on
  stacked mutants.
- The **mtime trap**: a mutation restored from a copy older than the artefact leaves cargo thinking
  the build is current, so the **mutated binary reruns**. Caught only by reading the error text.
- A **hang scored as a kill**. "Killed by timeout" records that the process stopped responding, not
  that any assertion observed the mutant. The irony for the PR: **bug #8 was a hang** — the exact
  class of defect this convention scores as caught. A hang is now `INDETERMINATE`, never a kill, and
  an indeterminate entry means the sweep is not clean.
- A **sweep whose integrity lives in `assert` statements**, which vanish under `PYTHONOPTIMIZE`.
- A **canary trusted beyond its scope**. An import canary establishes *which tree ran*; it establishes
  nothing about whether any assertion can fail. Two properties need two canaries — the second a
  behavioural mutation that must be killed by a **named** failing test. "What the canary establishes
  and what it doesn't" is the phrasing to keep.
- The **phantom run**: a script written separately from the run that submits it, so when the write
  does not land nothing executes — yet a log file appears and a watcher reports a state. Three in one
  package. Rule now: read a watcher's verdict only after the log shows its own start marker **and** a
  count line.
- **Capture-time filtering destroying the evidence.** Nearly every long run in every package was piped
  through a `grep`, which decides what survives before anyone knows the questions. One package's
  "31 mutations, 0 survivors" is **withdrawn as unverifiable** for exactly this reason — the script
  was honest, the capture was not. Rule: capture raw, filter at read time; a result is only as durable
  as the log that can be re-read to check it.
- **Evidence destroyed after the measurement and before the question was asked** — a probe directory
  removed as scratch. A probe directory is an artefact; nothing that produced a number is removed
  while the number is still cited.
- **Work existing only outside version control.** Three tracked-adjacent source drafts moved out of a
  worktree while a sweep ran against it, with no restore step and no other copy. Durable fix: work in
  progress gets committed, even as a `wip:` commit. And: **isolate by checking out what you want to
  measure, never by subtracting from what you have** — a fresh `git worktree` of the commit under test
  removes the need to relocate anything.
- A **test fixture that hid a leak**: a redaction test whose secret also appeared legitimately in the
  output.
- A **check narrower than the thing it is trusted to cover**: a hash list over 3 of 7 files, a
  `ts-check` that only checked the golden without the feature it was added for, a dry run
  (`just -n ready-all`) that proves only that a recipe parses.
- A **mutation run carrying more than one edit**: the second edit failed to compile, the test never
  executed, and the log read like a dead mutant.
- A **mutation sweep over a red baseline**, which is no result at all.
- **Overstating what an artefact proves**: kill sets "predicted" by picking the nearest-sounding test
  name, then read as confirmation. The repair is to separate (a) killed by a named failing test, which
  stands either way, from (b) a kill set predicted before the run by a method that can be wrong.
- A **gate green on something that is not the tip** — twice. Caught both times by arithmetic: the test
  count must equal the previous baseline plus exactly the new tests.
- **A relay standing in for the source.** Three ports built their trace contract from one agent's
  prose summary of `crates/ostrel-sdk/src/propagation.rs`. Had the relay been wrong, all three would
  have implemented the same error **and the conformance harness would have agreed with all of them** —
  the "a fake built from the proto cannot catch a mistake about the proto's meaning" failure one level
  up. It *was* wrong in part, and was corrected by reading the file. Rule adopted: one port reads the
  source, the orchestrator broadcasts, and a cited line is opened rather than quoted second-hand.

The structural antidote, in one sentence for the PR: **every check we trust should have one case
proving the check itself has teeth.**

---

## Part 6 — cross-cutting technical findings for the PR

- **Conformance to Rust meant bypassing each language's own OpenTelemetry helpers.** Python and Java
  independently concluded they must not use their OTel library's propagators or `TraceState` and must
  parse and hold the header themselves: Python's baggage API has no metadata slot and its propagator
  validates properties without storing them; Java's `TraceState` builder caps at 32 and *replaces*
  duplicate keys where Rust keeps both. Java's plan therefore reproduces more than Python's dict-based
  `TraceState` can. One sentence, not three ADRs.
- **The baggage-key asymmetry.** `@opentelemetry/api` 1.10.0 validates nothing about keys — it stores
  space, `=`, `,`, `;`, tab, `é` and the empty key. In Rust the library itself refuses non-token keys,
  so the filter is the library's; in TypeScript nothing refuses them, so the filter must be ours. **A
  port assuming parity of libraries ships a silent hole.**
- **Where a port cannot reproduce Rust, the divergence is declared and tested**, never left silent:
  named cases in an ADR, a test asserting the divergent behaviour so it cannot drift, and a line in
  this description. A silent divergence is indistinguishable from a bug until someone depends on it.
- **Wire ordering is part of the contract.** Wherever Rust uses `BTreeSet`/`BTreeMap` to decide what
  goes on the wire, the order is normative and every other SDK must reproduce it explicitly. The traps
  are language-specific and quiet: Java's `TreeSet<String>` compares whole strings where Rust's `OpId`
  compares `(package, service, method)`; TypeScript's bare `.sort()` is UTF-16 code-unit order, which
  coincides with Rust's byte order for ASCII only; `Object.keys()` and `Map` are insertion order —
  deterministic and wrong, the hardest kind to catch. Pin each with a test whose input is neither
  sorted nor reversed, and mutate by removing the sort, reversing it and changing the comparator —
  **not** by swapping container type, the mutation that fooled Python.
- **A resent stream item must put the original bytes back on the wire.** The node dedups items by
  `(seq, payload_hash)` over the bytes it *receives*, with no node-side re-encoding to save it;
  protobuf encoding is not canonical, so one differing byte makes the node see a new item and the item
  is delivered twice — a silent at-least-once violation on the path meant to prevent exactly that. The
  test must make re-serialization **visible** (a serializer whose second call yields different-but-
  valid bytes), because resending and comparing passes even when the code re-serializes.
- **`executed: NO` is a contract change binding on all four SDKs** (ADR 0924): when every sending was
  *proven never written*, `executed` is `NO`, not `UNKNOWN`. The Rust SDK reported `UNKNOWN` and that
  was a bug. "Proven never written" is strictly stronger than "failed", and only it licenses `NO`; a
  keyed call where any earlier submission may have been written stays `UNKNOWN`. `NO` requires the
  proof for **every** sending — one sending without it degrades the call to `UNKNOWN`.
- **The `protoc` pin is a correctness matter, not hygiene.** `taiki-e/install-action`'s protoc manifest
  tracks protobuf's old `3.x` numbering (its `latest` is `3.37.0` → release v37.1) and **cannot name
  28.3 at all**, so the e2e job was installing 37.x and passing only because the dev container already
  had 28.3 on its PATH. Generated messages carry a runtime-version check: gencode from a much later
  compiler asks for a runtime newer than the SDK can resolve and fails at import, months later and far
  from the cause. Both jobs now install the pinned release by `curl` + `sha256sum --check`, with the
  version and digest in the workflow `env`, and the archive must be the one carrying
  `include/google/protobuf/` because `proto/ostrel/options.proto` imports `descriptor.proto`.
  Reported **separately** from the CI fix: the gencode/runtime hazard outlives this workflow.
- **Process finding, from the same place: "mirror the step that works" is only safe once you have
  checked the working step works for the reason you think it does.**
- **A deleted test is accounted for one by one, by name** — the file and test that now covers the
  behaviour, or a plain statement that it is uncovered and why that is right. A summary is not an
  account; a list is. Recomputed from git by the reviewer, never taken from the author's table.
### Broken documentation links — recounted first-hand, and two of them are ours

Scanned every relative Markdown link under `docs/` on both trees. **`master`: 14 broken. This tip: 16.**
The earlier note's count of 14 is right *for master* and its enumeration omitted one of them: it listed
ADR 0469 but not **ADR 0468**, which has the identical dangling link to the never-written ADR 0445 — a
near-duplicate pair easy to miss by eye. The 14 are ADRs 0073, 0368, 0468, 0469, 0523, 0564, the two
`template.md` placeholders, the four `…` cells of the ADR index, and M4's two.

**The sentence "none in anything M9 added" is no longer true.** The two new ones are both in
`docs/adr/1000-…md:8`, which cross-references **ADR 0960** (Java, lands with 9d) and **ADR 0980**
(Python, lands with 9g). They are forward references that resolve when those packages merge — but they
are broken on the current tip, and **nothing in the gate checks link targets**, so only this scan would
have caught them. The scan is re-run at the final gate and the PR states the result then; if either
package does not land, those links must be removed rather than shipped dangling.

### `check-licenses.sh:28` — confirmed, and it is an *error*, in a file new in M9

Run on the host: `shellcheck sdks/python/scripts/check-licenses.sh` exits 1 with
`SC1087 (error): Use braces when expanding arrays` on
`check testkit "$project[testkit]" "$permissive;$test_only"`. Three corrections to the earlier note:

- It is **error** severity, not an advisory.
- The file is **not pre-existing** — it does not exist on `master` at all; it is 9a's, written this
  milestone.
- It is genuinely a false positive *about intent* (`$project` expands and `[testkit]` is literal, giving
  `ostrel[testkit]`), but CI's shellcheck set is
  `scripts/release/*.sh scripts/sdk-versions.sh scripts/sdk-versions-test.sh`
  (`.github/workflows/ci.yml:184` — the earlier note cited `:168`, which is the `sdk-versions` job),
  so the file is outside it only by the shape of that glob. **Done, at `f8ba3b059`**; see Part 12 for
  what running shellcheck over everything the glob leaves out then showed.

**Recommendation: fix it**, `"$project[testkit]"` → `"${project}[testkit]"`, one brace, behaviour
identical. **Deliberately not done yet**: 9f and 9g both modify this file (the shipped/testkit licence
split), so editing it before their merge manufactures a conflict for no reason. Owed immediately after
the 9g merge, and covered by the `just ready-python` the final gate runs anyway.

### `ci.yml` has no `merge_group` trigger, and neither does `release.yml`

Confirmed: `grep -rn merge_group .github/` returns nothing. `ci.yml`'s triggers are
`push: branches: [master]` and `pull_request`; `release.yml` adds `tags: ["v*"]` and
`workflow_dispatch`. The trigger block is **byte-identical to `master`'s**, so this is pre-existing, but
M9 widens the consequence: `ci.yml` went from **5 jobs to 10**. If the maintainer ever adopts a merge
queue, a `merge_group` event starts **no job of either workflow**, so every required status check either
never reports (and the queue stalls) or is not required (and the queue merges unchecked). The trigger has
to be added to both workflows, not only to M9's new jobs.

### `just release-dry-run-image` needs a buildx builder of the `docker-container` driver

A prerequisite for whoever runs the dry run locally, already documented in two places and verified at
assembly: `scripts/release/build-image.sh:3-4` ("Needs Docker with a buildx builder of the
docker-container driver") and the recipe comment at `justfile:212-216`, which also names QEMU for arm64
and `BUILDX_BUILDER` for naming one by hand. The OCI exporter the script uses is not supported by the
default `docker` driver. CI is unaffected: both image jobs run `docker/setup-buildx-action`.

### Commit history: three overstated subjects and a five-commit non-bisecting window

All four read from `git show` at assembly, not carried forward:

- **`345b70c45`** — subject says "the vocabulary has cancel_stream, **and the driver cancels a stream by
  its call id**"; the commit changes `sdks/conformance/vocabulary.md` alone, 2 insertions. The driver
  change lands four commits later.
- **`4075b72d2`** — subject says "…**the driver's assertion file removed**…"; the commit changes docs,
  scenarios and a test, and no driver source. That change lands later too.
- **`84b997614..894a19e12` does not bisect, and the window is five commits wide.** `84b997614` adds the
  two `cancel_stream` scenarios (two `.yaml` files); `rust_driver.rs` is touched by exactly one commit in
  that range, the last — `git log -S'cancel_stream' -- …/rust_driver.rs` first matches at `894a19e12`.
  So those two scenarios fail at `84b997614`, `345b70c45`, `dd100d54c`, `4075b72d2` and `6c935fe94`.
  The two overstated subjects above are not a separate curiosity: `345b70c45` claims precisely the work
  whose absence makes the window non-bisecting.
- **`f807f0886`** — subject says the conformance driver "answers serve, ready, shutdown, served, release
  and reports"; it adds `contract.ts`, `responder.ts` and `contract.test.ts` and **does not touch
  `driver.ts`**, so at that commit all 53 responder scenarios answered `unknown_command`, which is what
  `scenarios1.log` showed. The dispatch lands at **`6c6805694`**, whose subject is nearly the same
  sentence. History was not rewritten; the follow-up completes it, and that is the right repair.

### New `[SD]` sentences in the spec, counted

M9 changes seven spec files. Added lines carrying `[SD]`: **`30-sdks-codegen.md` six (two replacing
existing ones), `04-repository-crates-build.md` five, `05-binary-subcommands.md` one (replacing one).**
Under the repository's own rule, `[SD]` marks a choice made where the spec was silent, so these are the
decisions the maintainer is being asked to notice. The one the record singled out is real and is in
§30.4: *"A call every sending of which was proven never written … is reported `UNAVAILABLE` with
`executed` `NO` [SD]"*, citing ADR 0924 — the contract change that binds all four SDKs.

### 9h's deferred workflow-test items P1–P5, read rather than relayed

Read from `xtask/tests/workflows.rs` (40 tests) and `scripts/release/` at assembly. **None of P1–P4 is a
path to a registry without a tag**; they are hardenings of the *test*, and the reasons are specific:

- **P1, `write-all` on a gated job.** `grants_a_write` already treats a one-word permission
  (`write-all`) as a grant (`workflows.rs:133-140`), so such a job counts as writing somewhere and must
  be gated. What is *not* enforced is least privilege on a job that is already gated. The gate is the
  guarantee; the breadth of its token is a separate, lesser concern.
- **P2, pinning the triggers.** There is no rule fixing the `on:` block, but the two triggers that could
  matter are covered otherwise: a job-level `uses:` is reported as "calls a workflow the test cannot
  read" (`workflows.rs:194-195`, with two tests), and `is_gated` requires the condition to equal the tag
  expression **exactly** after whitespace normalisation (`workflows.rs:86-88`), so no added condition can
  dilute it. A `pull_request_target` trigger would still face that gate with a base-branch ref, which no
  tag expression accepts — reasoning, not a tested rule, and stated as such.
- **P3, requiring the PyPI decision step.** The test allows the `pypi` job to mint a token and does not
  require it to contain that step, so deleting the step would not be reported. Deleting it breaks
  publishing; it does not open a registry.
- **P4, whitespace variants in secret matching.** `names_a_secret` lowercases and matches the bare word
  `secrets` on identifier boundaries (`workflows.rs:104-118`), so detection does not depend on what
  follows. A whitespace variant can only *lose the `github_token` exemption* and produce a report, never
  hide a secret — conservative in the safe direction.
- **P5 is real and worth stating precisely, and it is narrower than the record had it.**
  `scripts/release/preflight.py:152` hand-builds npm's exchange endpoint,
  `{base}/-/npm/v1/oidc/token/exchange/package/{package}`, from documentation, and has met only a
  stand-in. It affects **the preflight's verdict only**: the actual publication
  (`scripts/release/publish-npm.sh`) lets the npm CLI (≥ 11.5.1) make the exchange itself and only
  asserts the job holds an OIDC token. So a wrong URL here yields a false preflight problem or a false
  reassurance, not a failed or unsafe publish.

### ADR index defect, and the rule it produced

- **ADR index defect, and the rule it produced.** A "keep both sides" merge resolution of
  `docs/adr/README.md` appended thirteen rows after the last linked row instead of in their numeric
  places, and rode through five later commits because nothing checked the order. Fixed. **An ordered
  table resolved by keeping both sides needs an order check afterwards**, and every merge from here
  runs it.

---

## Part 7 — licence and dependency policy (maintainer approval recorded)

Approved by the maintainer in session, and stated here as policy changes with their carriers rather
than passed over in silence:

- **`PSF-2.0`** on the *shipped* list — `typing_extensions`, which arrives via `opentelemetry-api`.
- **`MIT-0`** — `cffi`.
- **`Apache-2.0 OR BSD-3-Clause`** — `cryptography`.
- The **shipped / testkit split** those sit in, and the extension of ADR 0027's list for **test-only
  and release-time tooling never linked into the product** (certifi's MPL-2.0, EPL-2.0 test tooling,
  and the `build`/`twine`/`hatchling`/Gradle publishing plugins). Product dependencies stay
  permissive-only.
- The **`docs/architecture/dependency-rules.toml`** change (`[crates.ostrel-sdk-conformance]`).

The check was built up to the claim rather than the claim down to the check:
`check-licenses.sh` now installs `.[testkit]` and checks it, and `check-licenses-test.sh` is in
`ready.sh` with four cases, red-first (`mpl_that_ships` and `gpl_in_the_extra` both exited 0 before).

New runtime dependencies, by package: Rust — none beyond the workspace; Java —
`opentelemetry-api` (Apache-2.0); TypeScript — `@bufbuild/protobuf` 2.17.0 and `@opentelemetry/api`
1.10.0 (both Apache-2.0); Python — `cryptography`, `opentelemetry-api`, and `testcontainers` in the
testkit extra only.

---

## Part 8 — publishing: wired, dry-run-proven, never fired

Nothing was published and nothing reached a registry as a write. The tag gate was proven on the final
topology by **84 near-miss runs (12 refs × 7 scripts), all exiting 3 with no tool or registry call**,
and all 13 workflow-test mutations of the real `release.yml` fail correctly. Trusted publishing (OIDC)
at crates.io, npm and PyPI means the `release` environment holds only Maven's four secrets, and there
is **no fallback**: the scripts refuse a stored npm token, a job with no OIDC token, or an npm below
11.5.1.

**What cannot be proven from here, stated as the limit it is:** a registry *accepting* a publication;
the names, namespaces, credentials and policy; the Central Portal calls; the PyPI trusted publisher;
ghcr write permission; and the npm token-exchange path, which is encoded differently from npm's own
client and has never met the real endpoint. All of these are first exercised by the maintainer's tag,
after the eight-step pre-tag list in `docs/milestones/M9.md`.

**CI has never run on GitHub for this branch.** The PR is the first run of every new job.

---

## Part 9 — owed, pending and unproven at the time of writing

- *(the maintainer's decision, nothing blocked on it)* **Two shellcheck findings in the agent hook
  `.agents/hooks/rust-agent-check.sh`, which CI's shellcheck step excludes by name**: **SC2046
  (warning) at line 176** — `git -C "$ROOT" diff HEAD -- $(changed_rust_paths)`, where the word
  splitting looks deliberate, so the fix is a `# shellcheck disable=SC2046` with a reason rather than
  quoting — and **SC2016 (info) at line 155**, a `grep -E` pattern in single quotes, which is correct
  as written. The hooks change only with the maintainer's approval, and both are judgement calls
  about their code rather than defects, so neither was touched. Taking or silencing them, and then
  dropping `':!:.agents/'` from the step, is one keystroke.

- *(pending)* **9g (carrying 9f, the Python SDK and the cross-language matrix) is not merged.** Its
  agent was mid mutation sweep; the merge waits for a clean tree and a parked report.
- *(pending)* **9d (Java) is not merged.** Java tracing was still being built.
- *(pending)* **The `SIGTERM` drain test.** ADR 1041 says the Python responder "drains and exits on
  `SIGTERM`", and that is **unproven end to end on the async surface — the one the fixtures and real
  deployments use.** Settled by grep, not assumption, and re-read at assembly:
  - the delegate path **is** proven (`sdks/python/tests/test_public_surface.py:112-128` asserts
    `run_until(shutdown)` ending in a Drain and a Drained, and `tests/support/serving.py:79` drives it
    for many more tests);
  - a **signal becoming that shutdown** is proven only for `ostrel.sync`
    (`sdks/python/tests/test_sync.py:413` and `:429`, `SIGINT` → `KeyboardInterrupt` → drains);
  - **`SIGTERM` itself, with the fixture's `loop.add_signal_handler(signal.SIGTERM, stop)`
    (`sdks/python/fixtures/matrix/responder.py:148`) and `serving.run_until(stopping)` (`:151`), is
    exercised by nothing in the repository.** No matrix cell can reach it by construction: a cell drops
    its `ResponderProcess`, which uses `kill_on_drop`, and no cell calls `terminate()`.
  - The Rust equivalent is covered by `responder_drain.rs`.
  If this test cannot be made deterministic by construction, **the PR says the requirement is unproven**
  rather than shipping a test that passes for the wrong reason.
- *(pending)* **The `asleep` zero-advance scenario diff, when 9d hands it over**, must be played by
  Rust, TypeScript and Python — the scenario is shared and 9d owns none of those worktrees. First use
  of `ms: 0` in any scenario; TypeScript's and Python's `advance` have not been read for it.
- *(done, `f8ba3b059`)* **The one-brace SC1087 fix** in `sdks/python/scripts/check-licenses.sh:28`.
  The file is clean under `shellcheck -s sh -x -P SCRIPTDIR` after it and exits 1 before it, and the
  check still installs both environments.
- *(pending)* **Re-run the broken-link scan at the final gate.** Two links in ADR 1000 dangle until 9d
  and 9g land; if a package does not land, they are removed rather than shipped.
- *(pending)* **The deterministic-tests reviewer pass across the three SDKs' tests has not been done.**
  `.opencode/skills/deterministic-tests/SKILL.md` requires listing every `Duration` in the changed
  tests and saying what each bounds, and for each wait what else could have run, for each resource who
  else could hold it, for each negative what proved the opposite had its chance, and for each assertion
  the mutation it would not catch.
- **The keyed-call flake has no committed failing deterministic reproduction.** The plan is to split it
  into two deterministic tests that control the drop point, which is the fix rather than the repro.
- **9c is unticked**: no port's goldens have been compiled against a real runtime.
- `M9-PLAN.md`'s standing flag list still contradicts D5 as settled (it says `io.ostrel.options`; the
  repository and D5 both say `io.github.naharoo.ostrel.options`). The repository is right.

---

## Assembly log

| Step | Result |
|---|---|
| `wp/m9e` (`a3640fe77`) → `wp/m9` | merged `--no-ff` at `32ee9ea92`, **0 conflicts**, tree clean |
| `wp/m9g` (carries `wp/m9f`) | **not merged** — mid mutation sweep at the time of writing |
| `wp/m9d` | **not merged** — still building |

**`.brief` stays committed on the branch, by decision.** `/.brief` is in `.gitignore`, so it never
reaches a published package, and this milestone's own lesson is that *a harness must outlive its
result* — a helper deleted a `.scratch` directory and took the provenance of two banked verdicts with
it, unrecoverably. The evidence is worth more on the branch than the tidiness is; the maintainer can
squash it away at merge with the evidence in hand, which is a better position than deciding for them
by deleting it. The PR description points at this file.

**A trap that comes with that practice, worth stating for anyone who adopts it.** `git add -f` on a
gitignored path makes the file *tracked* on that branch while the path stays ignored elsewhere — and a
merge then **overwrites ignored files in the destination worktree without git's usual
"untracked working tree files would be overwritten" refusal**, because ignored files do not get that
protection. So a branch that commits its `.brief/` silently replaces another worktree's scratch of the
same name. Back the directory up **before** the merge, not after.

**One honest loss at this merge, by exactly that mechanism.** One file was clobbered: `m9/.brief/mut2.sh`, an orchestrator scratch mutation
script that was never committed anywhere. **My backup of `m9/.brief/` was taken after the merge, not
before, so the pre-merge content of that file is gone and I cannot say what it contained** — that is
the loss, stated rather than rounded off, and it is the same shape as the losses in Part 5. Nothing
cited in these notes rests on it: the bug #8 mutation results are in `.brief/bug8-mutation.log` and
`.brief/bug8-prop-mutant.log`, both still present. Every other file in `m9/.brief/` survived, and a
backup is now taken **before** the 9g and 9d merges.

---

## Part 10 — all three ports folded the node's refusal message into prose; only Python was fixed

Found at assembly while sizing the TypeScript matrix cells, and it is a **parity defect against Rust in
two shipped SDKs**, not merely a matrix inconvenience.

Rust keeps both halves as fields and renders the sentence from them
(`crates/ostrel-sdk/src/responder/serve.rs:38`):

```rust
#[error("the node refused the session {code:?}: {message}")]
Refused { code: RpcCode, message: String },
```

The ports built the sentence instead:

| Port | What a caller can read | |
|---|---|---|
| Rust | `code` **and** `message` as fields | reference |
| Python | `code` and `message` as fields | **fixed this milestone**, at 9g's request, for ADR 1043 |
| TypeScript | `code` as a field; **the message exists only inside the prose** | `sdks/ts/packages/sdk/src/responder/serve-error.ts:45-47` |
| Java | **neither** — `refused` passes `null, null, List.of()` | `…/sdk/ServeException.java:61-68` |

Java is the worse of the two: `ServeException.refused` discards the code as well as the message, so a
caller cannot branch on *why* a node refused its session without matching an English sentence — the
exact thing ADR 1043 forbids a fixture from doing, and the thing the standing rule says is a defect to
fix rather than a divergence to declare.

**It was found only because Python joined the matrix.** The matrix exposes SDK-*surface* defects, not
only interop defects, and it exposes them only in the ports that join it. That is a line for the PR in
its own right, and it is the strongest available argument for the remaining two ports joining.

## Part 11 — what enabling the TypeScript matrix cells would take (sized, not started)

Asked at assembly now that 9e is merged and the TypeScript row's "has not landed" reason is stale.
**It is writing a new fixture, not wiring one that exists.**

**Needs no change at all** — the harness is already language-agnostic:
`canonical_fixture_path` looks for `sdks/<slug>/fixtures/{caller,responder}` for every language
(`crates/ostrel-e2e/src/polyglot/fixtures.rs:20-25`); `Language::TypeScript` already carries slug `ts`
and sdk name `ostrel-ts` (`language.rs:24`, `:33`), which is exactly what the SDK exports
(`sdks/ts/packages/sdk/src/runtime.ts:2`); the window cells and the register work by convention, so
joining is deleting a row and building two executables (ADR 1042).

**Exists and is reusable**: the whole TypeScript SDK, including `Serve`, `Ready`, `ready()`,
`runUntil(AbortSignal)` and the drain timeout, all exported (`index.ts:80-82`); and the TypeScript
golden stub for `acme.orders.v1` at `crates/ostrel-codegen/tests/golden/ts/acme/orders/v1/orders_ostrel.ts`
— the same artefact Python's build script copies.

**Does not exist**:

1. `sdks/ts/fixtures/` — nothing. Python's equivalent is **477 lines over five modules**
   (`arguments`, `caller`, `responder`, `refusal`, `script`) plus a build script that generates the
   messages with `protoc`, copies the golden stub and writes the two executable wrappers. TypeScript
   needs the same shape with `protoc-gen-es`.
2. A line in `just polyglot-fixtures`, which today runs one script.
3. **The `ServeError` change in Part 10**, red-first, with export and surface tests — without it the two
   refusal cells would have to scrape prose, which ADR 1043 forbids.
4. The four-or-so mutations proving the new cells can fail in the direction they name, which is what
   made 9g's Python cells evidence rather than decoration.

**Cost, honestly:** this was a whole stage of 9g's work for Python, and it needs two scarce slot kinds —
`just ready-ts` for the SDK change, and an e2e-class matrix run with three Redis nodes, which must be
serialised. **The deciding factor is slots and the 9d critical path, not difficulty**: the pattern is
proven end to end by Python, and the harness needs nothing.

**The same question for Java, answered in advance:** `sdks/java/fixtures` does not exist either, and
Java needs *more* of the Part 10 change than TypeScript does. Item 3 is owed by both ports **whether or
not their cells land**, because it is a parity defect, so that part of the cost is not chargeable to the
matrix.

---

## Part 12 — CI shellchecks seven scripts of thirty-odd, and the rest happen to be clean

The brace fix was one line, but it raised the question the earlier note had not asked: **what else is
outside that glob?** The answer, read at `.github/workflows/ci.yml:184`, is that CI runs shellcheck
over `scripts/release/*.sh scripts/sdk-versions.sh scripts/sdk-versions-test.sh` and nothing else.
Grepping the tree for any second invocation found none: every other mention of shellcheck in the
repository is a `# shellcheck disable=…` directive inside a script. So **every `sdks/*/scripts/*.sh`
and every `scripts/*.sh` outside those two names — including `scripts/kind-acceptance.sh` — is
unchecked.**

Running the same command the workflow runs over all of them:

- the only finding in the whole set was the SC1087 now fixed;
- every other script is clean, and the set CI *does* check exits 0 as a control.

So the gate hole was real but costless, and **closing it cost one line and passes today** — done
at `2e47f3f16` on the maintainer's ruling, and then **corrected at `01671ecec`**, because the first
widening was itself only nearly true:

- **`-s sh` was wrong, not merely restrictive.** It forces POSIX sh on every file, so a bash script
  is read as sh and reported for using `local`. Dropping the flag lets each shebang decide and covers
  both dialects in one invocation. The earlier claim that a bash file needs *a second invocation* was
  false, and it was the kind of false that hides a file.
- **The widened glob still missed three scripts that ship or gate**: `sdks/python/ready.sh` — the
  Python gate itself — `sdks/python/conformance/run-driver.sh` and
  `crates/ostrel-codegen/tests/ts-check/check.sh`. A glob written by hand had already failed once
  here; writing a wider one by hand reproduced the failure immediately.

The step is now `git ls-files -z '*.sh' ':!:.agents/' ':!:.brief/' | xargs -0 shellcheck -x -P
SCRIPTDIR`: **the set is listed by git**, so a script in a new directory is checked by existing
there. Forty files, exit 0, `actionlint` clean, and a file with a finding makes the step exit
non-zero through `xargs` (checked with a deliberately broken script).

**Both exclusions are named in the job's comment rather than left silent**, which is the standard the
register row was held to. `.brief/` does not ship. `.agents/` holds the agent hooks, which are bash
and change only with the maintainer's approval — and they are **not clean**: `rust-agent-check.sh`
reports SC2046 at line 176 (`$(changed_rust_paths)` unquoted, where the word splitting looks
deliberate, so the fix is a disable with a reason rather than quoting) and SC2016 at line 155. That
is the maintainer's call to take or to silence, and until then the exclusion is visible.

The shape of this is the same as the ADR index find: the *completeness* question ("what is outside
the check?") paid, where the *correctness* question ("does the check pass?") had nothing to say.

## Part 13 — the `SIGTERM` drain test, and the two things it does not prove

Owed since 9g, and the last of the Python work. ADR 1041 has a responder fixture of the matrix drain
and exit on `SIGTERM`; the drain is the SDK's and is covered by `test_public_surface.py`, but **the
step before it — a signal becoming the shutdown `run_until` waits on — was reached by nothing.** No
matrix cell can reach it either: a cell drops its responder process, which kills it, and no cell
sends `SIGTERM`.

**The test exercises the fixture's own code, not a copy of it.** The wiring sat inline in
`fixtures/matrix/responder.py`, a module whose imports are generated, so a test could not import it.
It moved to a proto-free `fixtures/matrix/signals.py` (`stop_on_sigterm`), the fixture now calls it,
and `fixtures` joined pytest's `pythonpath` and mypy's path. A copied-out version of the wiring would
have tested the copy and proved nothing about what ships.

Red first, at `063a921c1`, with the module declared and unwired so the failure is the named condition
rather than an import error. Two details were worth the trouble:

- **An unhandled `SIGTERM` kills the test run.** The first red did exactly that — `Terminated`,
  exit 143, no test report at all. A fallback handler now sits under the one the test expects, so an
  unwired signal is absorbed and becomes a failure of one test.
- **The second red failed as a 30-second timeout naming only the test**, which says nothing about the
  cause. The test now races the drain against the fallback having taken the signal and fails on
  whichever arrives, so **both outcomes are conditions** and neither is read by waiting out a bound.
  The final red fails in 0.18 s with `the fallback took the signal, so nothing wired it to the loop`.

Green at `687889d21`; `./ready.sh` passes on the moved code — 1646 passed, every file fully covered.

**The guard has a test of its own**: deleting `if not stopping.done()` — the one line making a second
signal ask for nothing more — fails the second test by name with the `InvalidStateError` the loop
reports, while the first test still passes. Without that mutation the second test would have been
decoration, since it passes on code that does not have the guard's behaviour in any other respect.

**What it does not prove, stated because the PR should not imply it:**

1. **Not that the fixture process exits.** The test drives `Serve` on the fixture's wiring in-process;
   the exit code a cell would see comes from `matrix/responder.py`'s `main`, which is not exercised.
2. **Not the real-node path.** The node here is `ScriptedPeer`, so what is pinned is the frames the
   responder sends on a signal, not a gateway's handling of them.

Both are reachable only by a matrix cell that signals its responder, which no cell does today. That is
a sized, named gap, not a defect.

## Part 14 — the refusal-surface parity fix, owed by two ports

From Part 10, now scheduled rather than merely found:

- **TypeScript — done**, red at `fd385d685`, green at `a65ede800`. `ServeError.nodeMessage` carries
  what the node said, as it said it; `message` stays the sentence built from the status and those
  words. `Error.message` is the prose in JavaScript, so the field could not take Python's name for
  it — **a divergence the host language forces rather than one the port chose**, which is the only
  kind that should survive a parity review. The test's words are chosen so that no way of recovering them from the prose works: they carry
  the separator the sentence uses and repeat the sentence's own opening. Dropping the one line that
  carries them is the red, so the field has a test of its own. The whole TypeScript gate passes on a
  cold tree: 79 files, 1836 tests, `serve-error.ts` at 100 %.
- **Java, immediately after 9d merges**: the same shape, the same test, in `ServeException.refused`,
  which today discards the code as well as the message.

Both follow ADR 1043's existing rationale rather than inventing one; a new ADR only if the Java or
TypeScript case decides something 1043 did not.

---

## Part 15 — `just ready-ts` had never passed from cold, and CI runs it only from cold

Found by running the TypeScript gate for the refusal fix, and it is the most serious thing assembly
has turned up after the refusal surface itself.

`npm run ready` ran `format:check && lint && build && …`. eslint is type-checked here, and the
packages reach each other through their published entry points, so **with no `dist` every
cross-package type resolves to `error`** and the lint reports hundreds of failures about code that is
fine. The build that would have produced those declarations runs *after* the lint.

That is exactly the sequence CI runs: checkout, `npm ci`, `just ready-ts`
(`.github/workflows/ci.yml:215-233`, `justfile:186-187`), on a runner with no `dist` and no cache of
one. Reproduced in the container from a tree with **no `node_modules` and no `dist`**: the gate
stopped at lint with **308 errors**, none in a file this branch touched. With the build first, the
same cold tree passes every step — format, build, lint, 1836 tests with coverage, the golden check
and the licences, exit 0.

**Fixed at `21cf91ff8`**, by moving `build` before `lint` in the one script. No lint rule, no
configuration and no source changed.

Why nobody saw it: locally the tree has been built, so `dist` is there and the order never matters.
**There is no `master` baseline to compare against** — `sdks/ts` does not exist on `master` at all
(`git ls-tree master sdks/` is empty; the TypeScript skeleton is `2586257ce`, this milestone), so
this is a gate that M9 adds and that would have gone red on its own first CI run. Both halves of that
sentence matter for the PR: the defect ships with the gate, and the PR is the first thing that would
have run it.

**Owed, and recorded so it cannot be lost:** the same question for `ready-java` and for
`ready-python` from cold. Python is answered — `ready.sh` builds its venv and its fixtures as its
first two steps, and it has been run from a bare tree here. **`ready-java` from cold is 9d's to
answer**, since the Java SDK exists only on that branch; the maintainer has asked it there, and it
stays on this list so that it cannot fall between the two.

## Part 16 — the TypeScript row of the register now says what is true

`crates/ostrel-e2e/src/polyglot/register.rs` said the TypeScript SDK "ha[s] not landed". It has. The
row now says that the SDK has landed, that the matrix needs nothing of it that is missing, and that
writing the two fixtures is the whole of the gap — which is what Part 11 sized.

The row stays, because the fixtures are genuinely unwritten and the register's own test reads the
repository to check that claim: a port that builds its fixtures and leaves its row behind fails. The
**Java row carries the same stale reason** and comes true or false only when 9d merges; it is on the
owed list for that merge.

---

## Part 17 — the integration branch gated from cold, all three languages

Run on the free slot before 9d lands, because "each package was green" and "the branch is green from
cold" are different claims and only the second one is the PR's.

| Gate | How cold | Result |
|---|---|---|
| `ready-ts` | no `node_modules`, no `dist`, no `*.tsbuildinfo`, then `npm ci` | **exit 0** — 79 test files, 1836 tests, 100 % lines |
| `ready-python` | no `.venv`, no generated wire modules, no built fixture executables | **exit 0** — 1646 passed, 7 deselected, every file fully covered |
| `just ready` | `CARGO_TARGET_DIR` of its own, so nothing was reused | **exit 0** — through fmt, lint, arch, test, doc, deny and machete |

The TypeScript one is the one that mattered: it shows the ordering fix of Part 15 holds **on the
merged branch**, not only in the tree where it was found.

**Two honesties about this run.**

1. **The Rust per-step counts were not captured.** The three gates wrote their output to `/tmp`
   *inside* the container, which is gone; what survives is the exit code of each, the tail of the
   Rust log — deny's `advisories ok, bans ok, licenses ok, sources ok`, machete's `didn't find any
   unused dependencies`, then `Done!` — and the TypeScript and Python summaries grepped while the
   container lived. So the Rust claim here is *the gate passed end to end*, not a test count. The
   final gate before the PR states the counts.
2. **The tree moved under the run.** `ci.yml` and `.brief/*.md` were edited while the Rust gate was
   building. Neither is read by `fmt-check`, `lint`, `arch`, `doc`, `deny` or `machete` — but
   `xtask/tests/workflows.rs:892` **reads every `.github/workflows/*.yml` from disk at test time**,
   so that one test ran against a `ci.yml` that was mid-edit and its result was worthless. Re-run
   afterwards against the committed file, hashes matched host to container:
   **40 tests run, 40 passed**, including `every_workflow_of_the_repository_keeps_the_rules`.

That second point is the sort of thing that would have made this run a false green: a gate that read
a file nobody thought it read, while that file was being written. The fix was cheap only because the
test names what it reads.

---

## Part 18 — the conformance suite was automated for one driver of three, and ignored what it did not know

Four findings of the full-branch review, all on the same seam: the suite that is supposed to prove a
port conforms could not fail for two of the three ports, and could not fail *at all* for a primitive
a port had never implemented.

### The matrix played Rust alone

`ci.yml` pinned `lang: [rust]` and `ready-all` played only the Rust leg, so two shipped drivers were
run by nothing automated. Both legs pass the whole suite: **125 played, 0 failed** each. Setup is
gated by leg — `setup-node` at 22.13 and `setup-python` at 3.11, the versions each language's own
gate pins — and the `python` arm of the recipe now builds its own virtual environment the way
`scripts/build-fixtures.sh` does, so the driver is started by the recipe alone. Neither leg needs
protoc.

**The cost is stated rather than discovered**: every leg plays all 125 scenarios, so the job's wall
time is the suite's time once per language, three times over. That belongs in the comment because a
reader of the PR should not find it out from a slow run.

### The TypeScript driver's own tests ran in no gate

`vitest.config.ts` includes `packages/*/src/**/*.test.ts`, and `conformance/vitest.config.ts` was
invoked by nothing — `checks/run.mjs` runs the golden checks' config alone. The tests of the driver's
clock, which implement the very `asleep`/`began` semantics this milestone has been fixing, could not
fail anything.

**Proved by making one fail**, not by observing that the config now lists the file: the gate reaches
`test:conformance` after `format:check`, `build`, `lint` and `coverage`, exits 1 there, and never
reaches `check:golden` or `licenses`. A correction to the review while we were there: the suite is
**20 tests across three files**, not 15 — 15 counts `it(` occurrences and `it.each` expands.

### An unpinned protoc in the one job that compares against protoc's output

`example-tests-python` installed protoc with `apt-get`, while every other job uses the
checksum-pinned 28.3. After the gencode-against-runtime finding this is a correctness matter: the job
runs the golden stub against what protoc produces, so the version that generated the committed code
and the version running the test have to be the one version.

### The suite ignored arguments it did not know — which is the milestone's signature failure

The normative sentence in `vocabulary.md` said an argument a command does not list "is ignored". In a
conformance suite that turns *this port does not implement the primitive* into *this port passes*:
when the `began` scenario lands, a port without `began` would play it under the old racy rule and
answer `ok`. **Every port was compliant and the false green was in the spec.** The maintainer ruled
the sentence changes; 9d takes Rust, Java and the vocabulary's own text, and this branch takes
TypeScript and Python.

Both drivers now carry the arguments each command lists, read from `vocabulary.md` and
`PROTOCOL.md`, and refuse anything else with kind `argument`, naming the argument and the command. A
command the table does not name is left alone, so `unknown_command` still answers first. `began: n`
settles a wait by the timers of that name that have begun in all — the same per-name total `waits`
already reports — rather than by how many are asleep at the moment of asking; `count` and `began`
together are refused as alternatives, and a `began` that is not a positive whole number is refused as
one. The error shapes are 9d's, so that four ports agree.

**Each table is held to its driver by a test**: Python compares it with the dispatcher's own command
sets, TypeScript reads the `case` labels out of the dispatch switch. A table copied by hand drifts,
and the drift is invisible until a scenario uses the command that was forgotten.

**Five mutations per port, all caught by name** — including the one that matters most, `began`
counting the timers asleep now instead of those that have begun. One of the two reds was a genuine
find rather than a formality: an explicit `"began": null` fell through to the waiting branch and hung
the command, because absence was read with `.get` rather than `in`.

**The gap check, with its answer recorded because the question had a possible bad one**: with
refusal in, the whole suite still plays — **125 played, 0 failed** against both refusing drivers — so
**no scenario passes an argument the vocabulary does not list**.

### The open question about the result-ack pair: both ports are racy, unlike Java

9d cleared the Java SDK by reading its arming, and named the condition that would make the steps racy
elsewhere: *re-arming on every pass of the loop rather than only on a changed moment*. **Both ports do
exactly that.**

- **TypeScript**, `sdks/ts/packages/sdk/src/responder/session.ts:494-522`: every pass makes a fresh
  `AbortController`, arms `sleep(waits.resultRetry, retryDue)` while a retry is due, races, then
  `timers.abort()`. One `began`, then a drop, per pass.
- **Python**, `sdks/python/src/ostrel/responder/session.py:331` with `arm_timers:637-638` and
  `until_something_happens:644-648`: `_timers` builds a new `sleep_until` each pass and every pending
  timer is cancelled at the end of it; `asyncio.wait` starts each one, so `_Timer._run` counts
  `began` before the cancel lands.

So the two `asleep` steps on `sdk-session-result-retry` are racy for TypeScript and Python, and the
reasoning that cleared Java does not transfer.

**And `began: n` does not fix these two steps.** The inflated count there comes from legitimate
re-arming, not from a leaked timer, so a per-name total grows once per loop pass in both ports; a
zero advance does not help for the same reason. The honest fix is for the scenario to stop relying on
the racy clause on that name. The scenarios are shared, so that is 9d's to decide; nothing here
touched them. **This is a reading, with lines, not a measurement.**

## Part 19 — a second agent wrote in this worktree, and what that does to a claim

While this work was in flight, a second fixer was pointed at `ostrel-wt/m9` and began writing:
`crates/ostrel-e2e/src/polyglot/{fixtures,mod,register_test}.rs` modified, `landed.rs`,
`landed_test.rs` and `sdks/ts/fixtures/` new, the last written five seconds before `git status` was
read. It was moved to a worktree of its own.

Nothing of it reached this branch: every commit here names its paths, and the three commits of this
work contain only their own files, which was checked by reading `git show --name-only` for each.

**What it costs is a claim, not a commit.** The conformance and unit results above stand, because
those legs read `sdks/ts/conformance`, `sdks/python` and the runner, none of which it touched. But
**nothing branch-wide can be claimed from a run made while the tree moved** — which is the same rule
the `ci.yml`-mid-edit false green taught earlier in this assembly, learned twice now in one
milestone, once from a gate reading a file nobody thought it read and once from two agents sharing a
tree.

There is a sharper hazard here than a stale result, and it is worth writing down: **`.brief` is
force-added on this branch**, so git's refusal to overwrite untracked files does not protect
anything under it. A `git stash`, `checkout` or merge run at the wrong moment would have taken
another agent's uncommitted work with no warning at all.

**The rule that came out of it is not "one writer per worktree".** A second fixer kept working in
this tree throughout, deliberately, under a file split where no path belongs to two agents: it owns
`release.yml`, `scripts/release/**` and `xtask/tests/workflows.rs`, this branch owns `ci.yml`, the
`justfile`, the conformance drivers and these notes. That costs nothing, because a commit names its
paths. What had to move was the agent writing *this* branch's files — and the move was not free
either: `cargo-run.sh` keys its build volume to the worktree name, so a new worktree rebuilds from
cold against two shared slots.

So the rule is: **agents may share a tree, but not a file; and no agent runs a destructive git
operation in a tree it shares.** `stash`, `checkout`, `restore`, `reset`, `clean` and `merge` are
the maintainer's, with the tree quiesced.

### Twice in one assembly, a snapshot was believed after it had aged

The two instances above are the same mistake at different scales, and neither was bad luck:

1. a gate read `ci.yml` from disk *while it was being edited* (`xtask/tests/workflows.rs:892` reads
   every workflow at test time), so that test's result was worthless and had to be re-run against the
   committed file;
2. a porcelain quoted a few minutes earlier was offered as evidence that the tree was quiet, and
   three commits had landed by the time it was read — checked rather than believed, and a file was
   found changing hash three times in twenty-four seconds.

A reader who sees one of these reads an accident. Both of them together are the finding: **a snapshot
of a shared tree is evidence only of the moment it was taken**, and every claim built on one has to
name the tip it was made at. That is why every result in these notes carries its commit — the
conformance and mutation results are `a5ca9fbda`'s, not the branch's.

### Read on a file this branch does not own, and reported rather than touched

`xtask/tests/workflows.rs` gains a test listing the triggers a workflow may run on: push,
pull request, **merge group** and run by hand. It passes, because it only rejects triggers outside
that set — but `merge_group` is on **neither `ci.yml` nor `release.yml`**, which this assembly
established separately. The test therefore describes a configuration the repository does not have,
and anyone who later tightens it from "nothing else" into "these four" turns a green gate red. Routed
to the agent that owns the file; nothing here touched it.

## Part 20 — a tool that cannot run returns nothing, and nothing reads as a pass

One failure mode was found seven times in one day, by several people looking at unrelated things. It is worth stating once, as one finding, because every instance of it was invisible for the same reason and would have stayed invisible under a reviewer who read the output rather than the mechanism.

**A check that cannot run returns an empty result, and an empty result is indistinguishable from a clean one.**

The cleanest specimen is the one that cost the least and says the most. `npx vitest run | grep FAIL` printed nothing, twice, while the `Executed` fix was being made. Read as output it said every test passed. It was a **startup error**: `rolldown`'s native binding was missing, so no test had run at all. The grep was correct. The pipeline was correct. `vitest` itself exited 1, as a later check confirmed. Every other instance below had something subtly wrong in the instrument; this one had nothing wrong anywhere except the inference drawn from silence.

The other six:

| Where | What it printed | What it meant |
|---|---|---|
| The post-publish Maven consumer check | exit 0 | the classpath was empty; it proved nothing about any published artefact |
| The register check | a pass | it could only ever see Python; the other three languages were never looked at |
| The mutation sweep | `SURVIVED` | the test class it needed was missing, so no mutant was ever killed or could be |
| A gate's arithmetic | an empty line | `bc` was not installed in the image, and the comparison it guarded always "passed" |
| A `grep --include=*.$ext` in this audit | no matches | the shell did not expand the variable, so the search could not have matched anything — and the absence it "proved" was about to become a finding stating the TypeScript SDK never sets `client_request_id`, which it does at `call.ts:147` and `raw-call.ts:83` |
| `check-licenses.mjs` on an empty listing | `0 shipped packages, every licence permitted`, exit 0 | nothing was examined, and the count was printed in the same breath as the verdict that ignored it |
| `check-coverage.py` on a report holding no file | `every file is fully covered`, exit 0 | nothing was measured |

What the seven have in common is that **the signal for "it worked" and the signal for "it could not run" are the same signal**. The defence is not more care in reading; it is to make the two differ:

- **Prove the negative could have been positive.** An absence found by a search is only as good as evidence that the search could have found the thing. Every "absent" in this milestone's audit was re-checked with a literal, single-path search after the first false negative, and the five earlier ones were re-checked afterwards too — all five held, but they held by luck until they were checked.
- **Count what was examined, and fail on zero.** A check that says *40 files, exit 0* cannot be confused with one that found no files. `cargo nextest` runs are read for "more than zero tests ran" in this repository for the same reason.
- **Make the tool's absence an error, not a silence.** `bc` missing should have failed the gate, not evaluated to nothing.

The generalisation that covers the lot: **a tool that cannot run must say so louder than a tool that found nothing**, and until it does, a green result from it is not evidence.

An eighth turned up inside the fix for the sixth and seventh, which is the best argument there is that the rule needs to be mechanical rather than remembered: the first test of the new licence suite passed on its very first run, before the script could read a given listing at all, because the script ignored the argument and read the real one — which holds exactly the two packages that case names.

## Part 21 — a path recorded in a document is a claim like any other

Six area reviews are what every MUST finding of this milestone's review rests on. For most of the milestone they existed **only under `$TMPDIR`**, while `.brief/review-1.md:8` cited their paths as if they were durable; the state document recorded one of those paths wrongly, which sent another agent searching the whole of `ostrel-wt` and concluding — reasonably, from what it could see — that the review did not exist.

Nothing had gone wrong yet. A temp sweep, a restarted machine, or the end of a session would have destroyed the evidence behind the review while every document still cited it confidently. They are committed now, as `.brief/review-area/*.md`.

This is *a harness must outlive its result* — the lesson the delayed-relay work arrived at — reaching the review layer, and it generalises past files: **a path written in a document is a claim, and an unverified claim about where evidence lives is how evidence disappears quietly.** The citation is not the artefact. A document that cites a path should be read as asserting that something is at that path, and that assertion is checkable in one command.

## Part 22 — the five parity areas, read not run

Five areas of the caller SDKs were audited by reading the three ports against the normative text — the proto, §12, §13, §16, §17, §30, and the conformance vocabulary — rather than by running anything. Rust was used as *a* reference, not as the specification. **Everything below is read, not measured**, on the tip each line names.

One finding, now fixed, and four areas clean:

| Area | Verdict |
|---|---|
| `executed` representation | **Ports differed.** TypeScript had three values where the wire has four and folded `EXECUTED_UNSPECIFIED`, with every unrecognised number, into `unknown`. Fixed, with the spec sentence that was missing. |
| The interrupted-outcome table, including never-written → `NO` and the "may have been written" downgrade | Agree, all three |
| Empty and unexpected frame kinds | Agree, all three |
| Cancel-reason limit | Agree, and deliberately: all three count **code points** (`chars().count()`, `Array.from(…).length`, `len(str)`). A naive JavaScript `.length` would have counted UTF-16 units and diverged from the other two on any astral character |
| `CallState`, resubmission count, `client_request_id` across resubmissions, half-close `seq` | Agree, all three |

**The ten fixtures the fix touched are a finding, not churn.** Each stand-in node omitted `executed` on an outcome §12.5 says a node always sets, and each test passed **only because the SDK papered over the omission**: the leniency in the implementation is what allowed the test data to be wrong, and the wrongness was invisible for exactly as long as the leniency was. It is the same shape as the `vocabulary.md` sentence that said an unknown argument is "ignored" — a tolerant reader makes a malformed input undetectable, including a malformed input in its own tests. The proof that the fixtures were lying rather than the assertions is that two expectations had to move from `'unknown'` to `'no'`: once the stand-ins sent what §12.5 requires, the assertions that had agreed with the old reading disagreed with the wire. The Rust and Python fixtures had been sending `executed=NO` for a pre-acceptance end all along (`stub_long_call.rs:847,858`, `test_client.py:123`), so the TypeScript suite was alone in never having been held to it.

**Wire ordering was read in full as a second pass**, after being reported half-read rather than left under a green table. Eight rules, all three ports:

1. **The header is first and once** — structurally, in every port: it is handed to the transport when the stream is constructed (`transport.rs:299`, `conversation.py:191`, `wire/call-stream.ts:41`), so no port has a way to write a second one.
2. **Item `seq` starts at 2 exactly when the header carried item 1** — `client.rs:170-172`, `streaming.py:182`, `streaming.ts:336-338`.
3. **The grant of `up` is charged for that first item at acceptance** — `streaming.rs:420-422`, `streaming.py:179-180`, `streaming.ts:336-337`. Rust charges it for every pattern and TypeScript and Python gate on whether the pattern sends items; the wire is identical, because a `REQUEST_STREAM` has no sender to draw on the credit Rust reserved.
4. **`send` refuses an item larger than the window before writing anything**, then waits for credit, then writes at `next_seq` and advances — the same five steps in the same order in `streaming.rs:255-276`, `streaming.ts:233-247`, `streaming.py:487-498`.
5. **Concurrent sends cannot interleave `seq`** — and each port enforces it by a different mechanism: Rust by `&mut self` on the sender, TypeScript by a serialising queue, Python by an `asyncio` lock. Same invariant, three shapes, none of them accidental.
6. **Half-close carries `next_seq`, needs no credit, and is refused after a close or after the call ended** — identically in all three.
7. **A sending half given up without being closed writes `Cancel{DROPPED_SENDER}`** — Rust in `Drop`, TypeScript and Python in an explicit `abort()`, since neither language has destructors. The frame and the reason are identical; the trigger is what the host language forces, and the TypeScript doc comment says so outright.
8. **Detach writes one pre-built frame and then waits `sdk-detach-grace`, 5 s, for the gateway to close** — the same named wait and the same value in all three.

No divergence in any of the eight. Recorded as a result, with the method stated: nothing here was run, and a reader who wants it measured should ask for the harness of Part 23 rather than trust this table.

## Part 23 — what the conformance suite cannot see, by construction

The `Executed` divergence passed 125 scenarios on every port, every time, for the whole milestone. It was never going to be caught, and the reason is worth more than the bug.

**The suite's node is a stand-in a scenario writes frame by frame, and every frame it can write is one a conformant node sends.** §12.5 forbids a conformant node from sending `EXECUTED_UNSPECIFIED` in a `Final`. So the case that divided the three ports was unreachable from a scenario — not missed, *unreachable*. Fourteen scenarios assert `executed`; none of them could have been the one.

The same hole covers every enum the four ports decode — `OutcomeCode`, `RejectReason`, `CallState`, `Executed`, every `oneof` — and the face of it that needs no misbehaviour at all is forward compatibility: the day a value is added to one of those enums, four SDKs will read it, and nothing in this repository compares how.

It is a **deferral**, not a decision, and it is written into `docs/DEFERRED.md` as a sized row: what is missing, why the vocabulary cannot express it today (it names enum values by the proto's names, so a number the proto has no name for cannot be written), who should take it (the milestone that next changes a wire enum), and what waiting costs. A question measured and closed becomes an ADR; work identified and not done becomes a row. This is the second kind.

## Part 24 — two things about this branch's files that an auditor will trip over

Neither is a defect; both are the sort of thing that costs someone an hour if they meet it cold.

- **`build-npm.sh` contains the literal text `npm publish --dry-run`**, and the job that runs it is ungated. It is deliberate and credential-free — a dry run is how the packaging is proven — but anyone auditing publication by grepping for `npm publish` will hit it and have to read the script to learn it publishes nothing. The workflow test's `WRITES` list has never looked inside scripts, by design, so the test will not flag it either.
- **`just release-scripts` names its test scripts explicitly**, so the new Maven-consumer cases had to be added inside `check-published-test.sh` rather than given a file of their own. The recipe wants a glob or a split next time someone is in the `justfile`; it is not urgent and nothing is untested because of it.

## Part 25 — the exit-code sweep: two checks that passed on nothing, and the rest proven safe

The `rolldown` incident said the inference might live in the repository's tooling and not only in a command typed once. Everything this branch owns was swept for the shape where success is inferred from **absent output** rather than from an exit code: the `justfile`, `ci.yml`, all nine shell scripts of the two SDKs, every npm script, the Node check scripts, the vitest configs and the two conformance drivers.

**Two hits, both mine, both now fixed test-first.** Each was *proven* by running it on an empty input before the fix, not argued from reading:

| Check | What it printed on nothing | Status |
|---|---|---|
| `sdks/ts/scripts/check-licenses.mjs` | `licences: 0 shipped packages, every licence permitted`, exit 0 — the count was in the message and nothing read it | Refuses a listing holding no package; takes a listing as an argument so a test can hand it one |
| `sdks/python/scripts/check-coverage.py` | `coverage: every file is fully covered`, exit 0, from a report holding no file at all | Counts what it measured, refuses a report holding none, and says how many (`66 of them` on the real run) |

The licence one produced a seventh instance of the failure mode **inside its own fix**: the first test of the new suite passed on the first run, before the script could read a listing at all — because the script ignored the argument, ran the real `npm ls`, and the real listing happens to hold exactly the two packages the case names. A passing test that proved nothing, for the same reason as all the others.

**What the sweep cleared, with the reason rather than a shrug.** Every one of these was run, not reasoned about:

- `echo "$SHA  file" | sha256sum --check` in `ci.yml` with an empty digest → **exit 1**, `no properly formatted checksum lines found`. Fails closed.
- `git ls-files … | xargs -0 shellcheck` with no input → **non-zero**. Fails closed.
- `npx vitest run` on a startup error → **exit 1**. So `npm run ready` *would* have caught the `rolldown` failure. The hazard was entirely in the ad-hoc `| grep`, which is the sharpest form of the lesson: the tooling was right and only the inference was wrong.
- The conformance runner on a directory with no scenarios → **exit 2, `no scenario is chosen`**. It refuses to pass on nothing. (Not my file; recorded as a cross-read for the harness fixer.)
- All nine shell scripts set `set -eu`; only two contain a pipeline, and in both the final command is the decision. **`pipefail` is deliberately not added**: they are `#!/usr/bin/env sh` and `pipefail` is not POSIX, so it would break under `dash`.
- Both vitest configs set `passWithNoTests: false` explicitly — the already-correct instance of this exact hazard.
- `check-wheel.sh` carries its own negative control: it breaks the installed package two ways and requires the proof to fail naming `Sender` each time.
- `example-tests.sh` reads an image revision with `|| true`; the empty result compares unequal to `HEAD` and rebuilds, so it fails **safe**, doing more work rather than less.
- The vocabulary tables return "nothing to report" for a command they do not name, which looks like the shape and is not: the reason is written at the function, the dispatcher answers `unknown_command`, and five mutations per port proved the tables are held to the drivers.

**The one `continue-on-error` in `ci.yml`, examined rather than noted.** The `coverage` job tolerates its own failure. What it guards is `just coverage`, which writes `lcov.info` and prints a summary and **asserts no threshold**, while the tests it runs are a gate in `test`; so the job reports and does not gate, and the flag is defensible. It now carries a comment saying that, because an unexplained `continue-on-error` cannot be told from an inert gate — which is this part's whole subject. The comment names the trap that matters: **an assertion added to `just coverage` is inert until the flag is removed**, so the first threshold anyone writes would silently not apply. In the same breath, a failing `just coverage` skips the artefact upload while the workflow still passes, so coverage could stop being produced at all and nobody would see it.

## Part 26 — the `Duration` inventory: what every wait in these SDKs orders on

The last item of the review's "could not check" list. Every `Duration`, `sleep`, `setTimeout`, `timeout`, polling interval and bounded wait in the TypeScript and Python SDKs, their test suites, their testkits, their conformance drivers and the matrix fixtures — classified by whether it orders on a **condition** or on **time**.

| Location | What it waits for | Verdict |
|---|---|---|
| `tests/support/aio.py` `bounded`, `GRACE = 30 s` | the awaitable; the bound only decides how a failure is reported | **Condition.** The bound never decides what passes, and the failure names what was waited for |
| `tests/support/aio.py` `eventually` | a predicate, yielding with `asyncio.sleep(0)` between passes | **Condition.** No wall clock at any point |
| `packages/sdk/src/testing/bounded.ts`, `GRACE_MS = 10 s` | the promise; the timer only names what was waited for | **Condition**, same shape as Python's |
| `conformance/src/clock.ts`, `conformance_driver/clock.py` | a scenario moving the clock; it "stands still until it is moved" | **Condition.** The drivers contain no real timer at all |
| `tests/test_timing.py` and every `ManualTime` test | `until_asleep(<name>)` — the timer being *asleep* — and only then advances | **Condition.** This is the model the rest are measured against |
| `tests/test_matrix_signals.py` (the SIGTERM drain) | `which_came_first(the drain, the fallback handler)` — a race between two conditions | **Condition.** The negative is read only after the opposite had its chance, and the comment says so |
| `testkit/_process.py`, `ready_within = 60 s` | a **line the child prints**, read with a deadline | **Condition**, and the announce pattern: the child says it is up, the bound only fails |
| `testkit/src/node.ts` `untilBound`, 30 s | the **ports the child prints on stdout** | **Condition.** The same shape 9e used to remove the `freePorts` race structurally |
| `testkit/src/node.ts` readiness probe, `PROBE_PAUSE_MS = 25`, within 30 s | polls the control port until it answers 200 | **Time, and unavoidable.** Justified below |
| `testkit/_control.py` `HTTP_BOUND = 30 s` | a socket read; bounds a hang | **Time, as a failure bound only.** Nothing passes because of it |
| `fixtures/matrix/script.py` `CALL_TIMEOUT = 600 s` | nothing — it is set past the matrix's own bound on purpose | **Time, justified in the source**: "a cell fails by its transcript, never by a bound of the fixture's own" |
| `fixtures/matrix/script.py` `DRAIN_TIMEOUT = 3 s` | nothing; it is a parameter of the behaviour under test | **Not a wait.** No assertion depends on real time passing |
| `tests/testkit/test_process.py`, a child that sleeps 600 s | nothing; the child is meant never to exit on its own | **Not a wait.** The test orders on the parent killing it |
| `testing/fake-node.ts` `setInterval(…, 1 << 30)` | nothing; it keeps the event loop alive | **Not a wait** |

**The one that orders on time, and why it stays.** The readiness probe asks the node's control port every 25 ms, for up to 30 s, until it answers 200. There is no event to wait for: the node announces the **ports** it bound on stdout, and `untilBound` already waits on that condition, but it announces nothing when it becomes *ready*. So the condition can only be sampled.

What makes it acceptable under the skill's rule is that **no passing path depends on the duration**: a node ready in one millisecond passes on the first probe, and the 30 s is reached only when the node never becomes ready, where it fails naming the URL and the bound. The 25 ms is a sampling interval, not a guess at how long readiness takes, and shortening or lengthening it changes nothing but how quickly a ready node is noticed.

It could be removed entirely, and the right fix is not in these SDKs. **Observation for whoever owns the node's startup contract:** the node already prints the ports it bound, and both testkits wait on that line as a condition; if it printed a readiness line the same way, the probe would go and the last time-ordered wait in either SDK would become a condition. This is recorded as an observation, not as a row of work for this PR — nothing here is blocked on it, and it cannot be done from the SDK side.

**Scope, stated plainly.** This covers `sdks/ts/**` and `sdks/python/**`, which is what this branch owns. The Rust end-to-end harness — `crates/ostrel-e2e` and the conformance runner — belongs to the harness fixer, whose byte-level proxy waiting on *the proxy seeing the frame* is the other worked example this table was measured against. Nothing in it was audited here, and nobody should read this table as covering it.
