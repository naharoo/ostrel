# M9 review: cross-language matrix, and the Rust product changes outside codegen

Reviewer area: (A) `crates/ostrel-e2e/src/polyglot/**`, `src/bin/polyglot_{caller,responder}.rs`,
`tests/e2e/polyglot{,_window}.rs`, the `just polyglot-fixtures` recipe, `.brief/mutate-stage2*.sh`,
`mutation-stage2-v2.txt`, `mutate-python.sh`, `mutation-python.txt`, ADRs 1040-1044. (B) `crates/ostrel-sdk/src`
(bug #8 `first_frame`, ADR 0924 `executed: NO`, the transport_test flake fix), `crates/ostrel` (`--data-bind`), the
proto split (`ostrel-gateway-proto` / `ostrel-proto` / `ostrel-values`), the mechanical import changes, and
`dependency-rules.toml`. Tip `251843db7`, diffed against `master`. Read only. Nothing was built or run; every
finding comes from reading the code and the committed evidence.

## Findings, most important first

### [MUST] The stale-row check of the register cannot fail in any gate, and ADRs 1042 and 1044 claim it holds against the repository
- `crates/ostrel-e2e/src/polyglot/register_test.rs:54` (`every_recorded_gap_is_a_language_whose_fixtures_this_repository_does_not_have`), `crates/ostrel-e2e/src/polyglot/plan.rs` (`Matrix::side`, `StaleGap`), `crates/ostrel-e2e/src/polyglot/fixtures.rs` (`canonical_fixture_path`), `docs/adr/1044-…md:26`, `docs/adr/1042-…md:30`.
- **What breaks:** the check looks at the file at `sdks/<slug>/fixtures/{caller,responder}`. That file is the
  *launcher a build writes*, not a source in the repository. `sdks/python/fixtures/.gitignore` ignores `/caller` and
  `/responder`, and `scripts/build-fixtures.sh` writes them. So the check reads a build artefact. It holds only on a
  machine whose build put the launcher there, and the only builder is `just polyglot-fixtures`, which builds Python
  alone. The two rows in the register (Java, TypeScript) have no build line, so their canonical paths never exist in
  any gate. The test passes vacuously in `just ready`/`just test`, where nothing builds fixtures, and in the CI e2e job too.
- **What goes unnoticed:** the TypeScript port lands `sdks/ts/fixtures/` (sources, as ADR 1044 prescribes) and adds
  neither its line to `polyglot-fixtures` nor the deletion of its row. Every gate stays green and every `ts_*` cell
  keeps printing "not yet in the matrix". This is the exact silent shrink ADR 1042's Context says the package exists to
  prevent ("a port lands, builds its two fixtures, and leaves its row … the matrix reports a gap, stays green").
- **False claims:** ADR 1044:26 says "the register's own test still reads the repository, so the two cannot drift apart
  without a failure". The recipe and the register drift apart silently, as shown above. ADR 1042:30 says "The register's
  rows are now claims about the repository … the matrix checks them against the repository on every run". The matrix
  checks build output, not the repository.
- **Evidence:** `git ls-files sdks/ts sdks/java | grep -i fixture` is empty, and `ls sdks/ts/fixtures` gives "No such
  file". The `polyglot-fixtures` recipe in the `justfile` is one line, `sdks/python/scripts/build-fixtures.sh`.
- **What I would do:** check the register against what *is* in the repository. A recorded language must have no tracked
  `sdks/<slug>/fixtures/` tree (`git ls-files`, or the directory's existence, since the generated parts are
  ignored). Separately, each non-Rust language must have a line in the `polyglot-fixtures` recipe exactly when it has no
  row (parse the `justfile`, or move the list into a file both read). Then correct the two ADR sentences.

### [SHOULD] The "a nanosecond before the bound" test cannot catch an off-by-one on the Welcome bound
- `crates/ostrel-sdk/src/responder/session_test.rs:4009-4033` (`a_node_that_welcomes_a_nanosecond_before_the_bound_keeps_its_session`).
- **The breaking change it would not catch:** in `Responder::first_frame` (`crates/ostrel-sdk/src/responder/session.rs`),
  change the bound to `within.saturating_sub(Duration::from_nanos(1))`, or make `ManualTime` reach a sleeper at
  `until < now` instead of `<=`. The test still passes.
- **Why:** the test calls `manual.advance(cap - 1ns)`, which with the mutant wakes the timer and removes it from `asleep`.
  It then `session.send(Welcome)`s straight away. That is a tokio mpsc send with room, so it completes without yielding,
  and the test runs on the current-thread runtime, so the responder task has not run yet. Only then does it await
  `session.register()`. When the responder finally polls, `Time::timeout` is `select! { biased; within, elapsed }`
  (`time.rs:227-239`), so the queued frame wins over the expired timer. The negative "the session is not ended a
  nanosecond early" is asserted without the timer having had its chance (skill §3), and the test's name claims more than
  its body checks.
- **What I would do:** right after the advance, assert `manual.asleep(waits::SESSION_WELCOME) == 1`. `advance` updates
  that state synchronously, so it fails at once for any mutant whose timer was reached. Send the Welcome after that.

### [SHOULD] ADR 1040 still states what 1042 and 1043 replaced, and one of its claims about transcripts is false; neither later ADR marks it amended
- `docs/adr/1040-…md:33`, `:35`, `:39`; Status lines of 1040, 1042 and 1043; `docs/adr/README.md:820-823`.
- Line 39 says the cost of a port includes "the two variables set in the end-to-end job of continuous integration". ADR
  1042 replaced that with canonical paths.
- Line 35 says stamped fixtures sit behind "a second environment variable per language and role", and that "a stamped
  Rust fixture is a build of the crate at another version". ADR 1043 rejects both: there are no stamped builds, and the
  release moves instead.
- Line 33 says "Every scripted answer carries the responder's own SDK name, so a cell that was served by something other
  than the responder it names fails". This is false for `stream-request` (the transcript is `digest 3`) and for
  `broadcast` (`branch <group> 8`). ADR 1041 owns up to broadcast only. In practice each pair gets a fresh cluster with
  only its own responders, so the risk is low, but the ADR claims a proof it does not have.
- The repo's own convention (ADR 0916) is that the Status line gets "Amended by …" and the index row follows. 1040 says
  only "Accepted", and 1042 and 1043 do not say "Amends 1040".
- **What I would do:** add "Amended by 1042, 1043" to 1040 and its index row, and "Amends 1040" to 1042 and 1043. Narrow
  the transcript sentence in 1043 or a new note (two of the five exchanges are tied to their responder by the cluster,
  not the payload). Or give `Digest` an identity: `Feed/Sync` could answer through a field that carries `<sdk>`.

### [SHOULD] Code comments cite ADR and milestone numbers (repo rule 5); the crates had none on master
- `crates/ostrel-e2e/src/polyglot/expectations.rs:15` "(ADR 1043)"; `crates/ostrel-e2e/src/polyglot/refusal.rs:4` "(ADR 1043)"; `crates/ostrel-e2e/src/polyglot/window.rs:5` "what ADR 1043 decides"; `crates/ostrel-e2e/tests/e2e/polyglot.rs:7-8` (links to ADR 1040/1041); `crates/ostrel-e2e/tests/e2e/polyglot.rs:24` "the first acceptance criterion of M1"; `crates/ostrel-e2e/tests/e2e/polyglot_window.rs:6` (link to ADR 1043). Also `sdks/python/scripts/build-fixtures.sh:3` "(ADR 1042)".
- **Evidence:** `git grep -n "ADR [0-9]\{4\}\|docs/adr/" master -- 'crates/*.rs'` finds nothing. The same command at `HEAD` finds the six lines above, all in this area.
- **What I would do:** say the reason in words, or drop the citation.

### [SHOULD] The caller fixture's call timeout is only 5× the failure bound of the step, not the 10× the skill requires
- `crates/ostrel-e2e/src/bin/polyglot_caller.rs:21` (`CALL_TIMEOUT = 600 s`), against `crates/ostrel-e2e/src/polyglot/participants.rs:16` (`ANSWERED_WITHIN = 120 s`). The Python fixture copies the same constant (`sdks/python/fixtures/matrix/caller.py:21,48`).
- Skill §1: a real-time quantity that changes what the system does must be "at least 10 times the longest failure bound
  of the scenario". Today the 120 s failure bound always fires first, so no outcome changes, but the comment ("out of
  reach of the matrix's own bound") holds at 5×, not at the factor the repo set.
- **What I would do:** use 1200 s or more (or the suite's `CALL_TIMEOUT`, which `wait.rs` documents as ten times the
  longest failure bound), and say in ADR 1041 that every port uses that figure.

### [SHOULD] `mutate-python.sh` does not do what its header promises; its evidence holds anyway
- `.brief/mutate-python.sh:45-58`, `:24-30`, `:89`/`:97`/`:105`.
- The header says each mutation "is scored by the *named* tests that fail" and that "a run stopped by a timeout (124,
  137, 143) is INDETERMINATE". But `score()` gives CAUGHT for *any* non-zero exit other than 124/137/143, whether or not
  a test was named. A build failure (101) or a filter matching nothing would count as a kill. There is also no
  `timeout` around `cargo nextest`, so a hang hangs rather than scoring INDETERMINATE. "MUTATION N WAS NOT APPLIED" is
  printed but not counted. That last one cannot produce a false CAUGHT on its own, because an unapplied mutation passes
  and scores SURVIVED.
- **The evidence holds:** in `mutation-python.txt`, every CAUGHT line has exit 100 and names its failing tests (lines
  161, 279, 439, 661). Every control passed. No "NOT APPLIED" line appears, and all three `sed` patterns match the
  committed fixtures (`responder.py:60`, `refusal.py:28`, `caller.py:50`). Mutation 3 failed 12 times with exactly
  `NoSuchFixture { language: Python, role: Responder, … }`, which is the claimed reason.
- **What I would do:** give it the scorer of `mutate-stage2-v2.sh` (CAUGHT only on exit 100 with a named FAILED test,
  `timeout` on every run, a not-applied mutation counted as INDETERMINATE). Otherwise the next run of this script is not
  evidence.

### [SHOULD] The branch carries 65 force-added scratch files from a gitignored directory
- `.brief/**`: `git ls-files .brief | wc -l` gives 65, and `git diff --stat master...HEAD -- .brief` gives "65 files
  changed, 29388 insertions". `.gitignore:10` is `/.brief`.
- The files include orchestration notes, gate logs, ad-hoc scripts, and a second copy of the Python fixtures
  (`.brief/python-fixtures/fixtures/matrix/*.py`) that will go stale against `sdks/python/fixtures/matrix/`. If they are
  meant as PR evidence, say so in the PR and keep only the evidence (the mutation scripts and their logs). Otherwise drop
  them from the branch before it opens.

### [NOTE] ADR 0924's `executed: NO` proof is sound; one arm is a latent over-claim
I traced every way to `Executed::No`. `Failure::interrupted` maps only `BeforeAccepted { NeverWritten }` to it
(`outcome.rs`). Only `RpcFailed::Unwritten` builds `NeverWritten`, and only `Attempt::failed_sending`
(`gateway.rs:545`) builds `Unwritten`, called from `Gateway::invoke` alone:
- On the first sending, a token renewal (`Unauthenticated`) sets `renewed`, and every later result then goes through
  `failed()`, never `Unwritten`.
- A second sending happens only after the first was proven never written, by `Unwritten` in the source chain or a remote
  `REFUSED_STREAM`. In `channel.rs` `Pool::send`, `Unwritten` is raised before `try_send_request`, or when hyper hands
  the request back (`failed.message().is_some()`).
- A silent sending maps to `NoNodeAnswered`, which is Unknown.
- `invoke_streaming` never calls `failed_sending`, so a streaming open stays Unknown, as ADR 0924 says.
- For keyed calls, `start_keyed` folds `may_have_been_written` over every submission. The deadline-cut path (`submitted
  == None`) sets it, and `without_proof_of_nothing_written` downgrades a final `NeverWritten`.

The tests pin each branch (`client_test.rs` `a_keyed_call_one_submission_of_which_may_have_been_written_never_ends_not_executed`,
`…_the_window_cut_after_its_header_was_written…`, `…_cut_by_the_attempt_bound_ends_unknown`,
`…_answered_unauthenticated_never_ends_not_executed`; `gateway_test.rs`
`a_request_never_written_and_then_cut_on_its_fresh_connection_may_have_been_written`). In each, removing the line under
test flips the assertion.

The latent over-claim: `RpcFailed::on_attach` (`gateway.rs:163-170`) maps `Unwritten` to `BeforeAccepted { NeverWritten }`,
so an attach would report `executed: NO` for a call that already exists. No path can reach it today, because
`gateway.attach` uses `failed()`. But it is the one place where a later refactor turns into a safety over-claim. I would
map `Unwritten` on attach to a cause that keeps the execution unknown.

### [NOTE] The flake fix leaves a test that still means something, and both outcomes are pinned deterministically
`crates/ostrel-sdk/src/transport_test.rs:1302-1334` lost only `executed == Unknown`, which the `Resetting` peer cannot
decide. It still asserts `Unavailable` and exactly 4 submissions; only `Link::Shared` sendings are counted, so the count
is the same whichever path each submission took.

Both outcomes are pinned elsewhere, at the real transport, by scripted peers:
- `Treatment::Refuse` (REFUSED_STREAM) gives `No`: `:1553` (unkeyed) and `:1737` (keyed, 8 sendings).
- `Treatment::Cut` gives `Unknown`: `:1577` (unkeyed).
- The keyed fold "an earlier submission may have been written, so the call stays Unknown" is pinned only against the fake
  gateway (`client_test.rs`). The keyed `Refuse, Cut, …` transport test at `:1712` asserts the last interruption, not
  `executed`.

Worth a line in the PR.

### [NOTE] The bug #8 fix is correct; one branch is untested and does not honour the drain deadline
`first_frame` bounds the Welcome by `session_open_cap` on the injected clock, and answers a stop via
`Ended::Stopped`. `Shutdown::requested` fires once (`session.rs:88-96`), so the serve loop's `Ended::Stopped => {}`
cannot spin. The stop test (`session_test.rs:4037`) proves the bound never came (`asleep(SESSION_WELCOME) == 0` with
the clock unmoved).

The property test `a_stop_is_delivered_once_and_every_later_read_of_it_waits_for_ever` does observe pending-ness: it
polls twice with `poll_now`. A level-triggered mutant fails it (`.brief/bug8-prop-mutant.log`, PROP=100). A mutant that
clears `signal` late would panic on re-polling a completed `async` block.

Not covered: a stop that arrives while waiting for a Welcome, from a responder whose *earlier* Session left attempts.
The loop reopens a Session, and that second `first_frame` waits up to `session_open_cap` (10 s) whatever the drain
deadline is (for example 3 s). It is bounded, and better than before the fix, but untested.

### [NOTE] The window cells check what the responder announced, not what the caller announced
`crates/ostrel-e2e/tests/e2e/polyglot_window.rs`, `announced_to_the_node`. In the served cases only the responder's
`sdk/version` is read back from `/api/v1/registrations`. A caller fixture announcing a nearby wrong version (an earlier
minor still inside the window) passes `Inside` and `Deprecated`. ADR 1043's "a participant that announced something else
fails its cell" holds for responders, and for callers only where the version falls out of the window.

### [NOTE] A test name claims more than its body checks
`crates/ostrel-e2e/src/polyglot/language_test.rs:22` `the_sdk_name_of_each_language_is_the_one_that_languages_sdk_sends`
compares the e2e crate's constants with literals (`"ostrel-python"`, …), not with the SDKs. Renaming the Python SDK's
`SDK_NAME` is caught only by the e2e cells. Java and TypeScript are not caught at all until they land. A rename or a
stronger test (read `sdks/python/src/ostrel/…` and the TypeScript package's constant) would make it honest.

### [NOTE] Proto split: nothing internal leaked into the published crate and nothing public is stranded; two API notes
- `ostrel-gateway-proto` (`publish = true`) holds only the gateway and options protos, the identifiers the SDK names,
  `canonical_descriptor_set`, `detail_code`, `op_options`, `reserved_metadata` and the literal macros.
- `NodeId`, `DekId`, `Ts` and `frame_bounds` moved to `ostrel-values` (workspace `publish = false`).
- The internal records stay in `ostrel-proto` (`publish = false`), which uses `extern_path` to point at the
  gateway-proto types instead of generating a second copy.
- The published `ostrel-sdk` and `ostrel-codegen` depend only on `ostrel-gateway-proto`.
- `proto/ostrel/options.proto` and `proto/ostrel/gateway/v1/gateway.proto` are symlinks (mode 120000) to the crate's
  copies, so there is one source. `protoc_rules.rs` reads `proto/`, so it covers them through the links.
- **API note 1:** the split made `identifiers::sealed` `#[doc(hidden)] pub`
  (`crates/ostrel-gateway-proto/src/identifiers/prefixed_id.rs:27`, re-exported in `identifiers/mod.rs`). Any downstream
  crate can now implement `IdKind`, while the doc at `:18` still says "Only Ostrel's own crates define kinds". In a
  published crate that is a convention, not a seal.
- **API note 2:** `ostrel_sdk::identifiers` went from re-exporting the whole module to an explicit list (it no longer
  exports `PrefixedId`, `IdKind`, `MAX_OP_NAMES_BYTES` or `OpIdLiteral`), and the crate doc example now imports from
  `ostrel_gateway_proto::identifiers::OpId` rather than `ostrel_sdk::identifiers::OpId`. Fine before the first release;
  worth stating.

### [NOTE] The "mechanical" import changes are mechanical
`git diff master...HEAD -- crates/ostrel-{core,backend*,registry,edge-*,control,auth,config,crypto,testkit} | grep '^[-+]' | grep -v 'use \|ostrel_proto\|ostrel_gateway_proto\|ostrel_values'`
leaves only `Cargo.toml` path swaps and rustfmt reflows caused by the longer paths: `attempt_number(`,
`unicast_to_group(`, `queue_expired(`, an `exchange_pattern:` line split, and a `ConformanceError::Setup` re-indent.
No logic changed.

`dependency-rules.toml`: the new `ostrel-values` and the internal-records `ostrel-proto` sit in `foundation` and depend
only on `ostrel-gateway-proto`. `ostrel-gateway-proto` depends on nothing. The SDK and codegen were narrowed to
`ostrel-gateway-proto`. The direction is still inward. (`ostrel-edge-grpc` and `ostrel-control` keep using the internal
records `CallMetadata`/`ForwardBlob`, as they did on master.)

### [NOTE] `--data-bind` is correct and well tested
- `with_data_bind` refuses unless the config has exactly one gRPC Listener.
- The loopback exemption in `loopback_only` covers only a gRPC Listener whose bind equals `exposed_data`. An HTTP
  listener, another gRPC bind, or `ops`/`control` on the same address is still refused (`settings_test.rs`, the
  `an_http_listener_on_the_address_the_data_flag_exposed_is_refused` family).
- A refused data bind binds nothing and prints no banner (`tests/dev.rs`).
- The banner text is pinned through the real binary (`tests/binary.rs`).
- Minor: after `on_free_ports`, `exposed_data` follows the Listener's new bind even when that is loopback. This copies the
  existing `exposed_control` behaviour and is used only by tests.

### [NOTE] The matrix machinery itself is sound
- **The product cannot be partial:** pairs and window cells are generated by macros and checked against `Language::ALL`
  × `Exchange::ALL` / `WindowCase::ALL`. A pair that runs asserts that it ran `Exchange::ALL`.
- **Transcripts compare exactly:** a `Vec` equality, no subset match. Each way a transcript can be wrong has a unit
  case (`expectations_test.rs`).
- **The caller's output is read after it ends:** after exit, both streams are read to end of stream.
- **Exit status is enforced:** a non-zero exit fails a matrix cell, and in the window it is an explicit
  `answered == false`.
- **Readiness is the fixture's own `ready` line.**
- **Plan errors fail; they never shrink the matrix:** `NoSuchFixture` and `StaleGap` (proven by the Python mutation 3).
- **Release derivation goes through the real window:** each case's release is derived from the stamp and the configured
  window, and `window_test.rs` asks the real `SupportWindow` what it makes of each.
- **`mutate-stage2-v2.sh` scores honestly:** CAUGHT only on exit 100 with a named FAILED test, a timeout on every run,
  binary hashes plus source hashes as the tree canary, and a behaviour canary. In `mutation-stage2-v2.txt` every CAUGHT
  fails for the claimed reason: run 6 "the responder was not refused: Ok(())" and `NotRefused`; run 9 the responder
  printed the SDK's own wrapping; run 12 `seen: ["failed: Ostrel(Failure { … })"]`. Every control passed.
- **Scope of those mutations:** they hit the harness (`window.rs`, `refusal.rs`), not the product. That fits their
  purpose (showing the cells can fail), but they do not show that the node enforces the window. That is covered at the
  wire by `judged_at_the_wire` and in `ostrel-core`.

## Determinism pass: every `Duration` in the changed tests of this area

| Where | Duration | Role | Verdict |
|---|---|---|---|
| `tests/e2e/polyglot.rs` `until_ready(GRACE)` | 10 s | failure bound of a condition (`ready` line) | fine |
| `polyglot/participants.rs:16` `ANSWERED_WITHIN` | 120 s | failure bound of the caller's exit | fine |
| `polyglot/participants.rs` `completed_after_exit(GRACE)` | 10 s | failure bound, output to end of stream | fine |
| `bin/polyglot_caller.rs:21` `CALL_TIMEOUT` | 600 s | changes behaviour; only 5× the step's bound | SHOULD above |
| `bin/polyglot_responder.rs` `DRAIN_TIMEOUT` | 3 s | used only after the assertions, on drop | fine |
| `tests/e2e/polyglot_window.rs` `session.next(GRACE)`, `refusal_after_sending(GRACE)`, `until_ready(GRACE)` | 10 s | failure bounds | fine |
| `session_test.rs` Welcome tests: `advance(DEFAULT_SESSION_OPEN_CAP)`, `advance(cap-1ns)`, `advance(100ms)` | injected clock | advance of a manual clock; 100 ms matches the backoff draw fixed to the window (`drawn_by(|w| w)`) | fine, except the negative in the 1 ns test (SHOULD above) |
| `session_test.rs` `within_real_time` | real-time thread | failure bound outside the paused clock (skill §1) | fine |
| `session_test.rs` property test `advance(Duration::MAX)` | injected | decorative (a `pending()` has no timer) | fine |
| `client_test.rs` `Answer::Delayed(9 s)` | paused time | timeline of the fake | fine |
| `transport_test.rs` `NODE_PATIENCE` | real time | failure bound of `tokio::time::timeout` | fine |
| `crates/ostrel/tests/binary.rs` `exit_within(60 s)` | real time | failure bound | fine |

Files are unique per test (`config_file` appends `Uuid::now_v7()`). Ports come from port 0 and are read back (the window
nodes use `on_free_ports`, the matrix uses the cluster). No changed test sets an environment variable or other
process-wide state; the matrix only *reads* `CI`, `OSTREL_E2E_POLYGLOT` and `OSTREL_POLYGLOT_*`. No sleep, no retry
loop. The responders are started and then the caller runs from node 0 straight after `ready`; the existing broadcast
scenarios (`broadcast.rs` `cluster_of_groups_with`) use the same ordering.

Glossary: no banned synonym in identifiers or log text of the area. "server crates" in the `ostrel-values`
description (`crates/ostrel-values/Cargo.toml`, `src/lib.rs:1`) means the node's own crates, not Responders. "node
crates" would avoid the banned word entirely (NOTE).

## Could not check
- I ran nothing: no cargo, no just, and no mutation of my own. Every "a test would not catch X" above comes from reading
  the code: tokio mpsc and biased-select semantics, and `ManualTime::advance`, which I read in full.
- The Python fixtures beyond the three `sed` targets, the TypeScript and Java SDKs, and the conformance harness
  (`a_node_that_drops_every_connection…`, `$one_of: [1, 2]`) belong to other reviewers.
- Whether `cargo publish` of `ostrel-gateway-proto` packages the `/proto` files whose canonical copies are now inside the
  crate (yes by `include`; not verified with `cargo package --list`).
- I did not run `mutate-stage2.sh` (v1); its committed log has no scoring, and v2 replaces it.

### Read in full
`polyglot/{mod,register,register_test,language,fixtures,fixtures_test,plan,exchange,expectations,participants,participants_test,refusal,fixture_args,window}.rs`;
`bin/polyglot_{caller,responder}.rs`; `tests/e2e/polyglot.rs`, `tests/e2e/polyglot_window.rs`;
`.brief/mutate-stage2-v2.sh`, `.brief/mutate-python.sh`; ADRs 0924, 1040-1044;
`sdks/python/scripts/build-fixtures.sh`, `sdks/python/fixtures/.gitignore`; the diffs of
`ostrel-sdk/src/{responder/session.rs,responder/serve.rs,gateway.rs,client.rs,outcome.rs,lib.rs}`, the new tests in
`session_test.rs`, `client_test.rs`, `gateway_test.rs`, `outcome_test.rs`, the `transport_test.rs` hunks and the
scripted-peer tests around them; `resubmission.rs`; `channel.rs` `Unwritten` and `Pool::send`;
`ostrel/src/{cli.rs,run.rs,dev/settings.rs,dev/banner.rs}` diffs; `ostrel-gateway-proto/{Cargo.toml,build.rs,src/lib.rs,src/ostrel.rs,src/identifiers/*,tests/surface.rs}`;
`ostrel-proto/{Cargo.toml,build.rs,src/lib.rs,src/ostrel.rs,tests/protoc_rules.rs}`; `ostrel-values/{Cargo.toml,src/lib.rs,src/ids.rs}`;
`dependency-rules.toml` diff; the `justfile` diff; the e2e job of `.github/workflows/ci.yml`.

### Skimmed
`plan_test.rs`, `expectations_test.rs`, `language_test.rs`, `window_test.rs` (first 120 lines), `refusal_test.rs` (names);
`mutation-stage2-v2.txt` and `mutation-python.txt` (every OUTCOME, CANARY and failure line, and the failure blocks of
runs 6, 9 and 12); `settings_test.rs`, `tests/dev.rs`, `tests/binary.rs` (new tests); the diffs of the mechanical import
changes in core/backend/registry/edge-*/control/auth/config/crypto/testkit (filtered as above); the `.brief` file list;
`docs/TESTING.md` (polyglot paragraph).
