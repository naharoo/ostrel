# M9 — four SDKs, and eight checks that could not fail

> **Draft.** Placeholders marked **[PENDING]** wait on `wp/m9d` and on the maintainer's push. Every claim below
> names the tip it was verified at; claims made by reading say so in the sentence that makes them.

## The finding this branch is actually about

The deliverable is four SDKs that speak one protocol. The **result** is something else, and it is the part worth a
reviewer's time:

**In one day, the instrument lied in four distinct directions, fifteen times, across tests, harnesses, gates,
release scripts and a specification — and every instance was found.**

Fifteen is the count **as of `912666ebc`**, and the number is given with a tip for a reason worth stating outright:
**the tally grew while this document was being written.** It was eight when the section was drafted, thirteen when
the merge landed, fifteen by the time the test-count question was settled — and two of the last three were produced
by people actively hunting the failure mode. That growth is the most honest evidence available about how common
these are: one day, one branch, and the count rose every time anyone looked properly.

- **Thirteen checks that could not fail** — *a check that cannot run returns an empty result, and an empty result is
  indistinguishable from a clean one.* Eleven returned a **false pass**. Two returned something worse: a **false
  agreement**. To settle whether a merge had lost 13 tests, `cargo nextest list` was run on both
  tips and matching lines counted; **both counts came back 0**, because the line pattern did not match nextest's
  list format at all. *Had the two numbers been compared as intended, `0 == 0` would have read as "no difference
  between the tips" and closed the very question the check was opened to settle.* It survived only because both
  numbers were printed instead of their comparison. **The second attempt at the same question made the same class of
  mistake again**: it compared `tail -40` of each tip's output, the two tails came back byte-identical, and identical
  tails say nothing whatever about totals. Truncation is the instrument failure this milestone had **already
  catalogued four times** — the review reports, the CI logs, a `tail -2`, a `tail -30` an hour earlier — and it was
  committed again *inside the investigation opened because a check had lied.*
- **One false red**, from a stale artefact: `sed -i.bak` preserves the original's mtime, so restoring a file after a
  red proof handed cargo a source **older** than the artefact built from the broken version. Cargo did not rebuild,
  and a correct tree failed. A green rerun would have "resolved" it; the mechanism was reproduced deliberately
  instead, and cleared with `touch`.
- **One false attribution**, manufactured by a test of ours (below).

A **thirteenth** arrived while this very section was being written, and it is the most valuable one in the set. A
one-line broken-link scan over the merged tree reported **zero broken links**. Zero was false: the `xargs -I{}`
substitution inside a nested `sh -c` never did what it was written to do. A scanner **proven against a deliberately
broken link** then found **ten**.

What makes it the most valuable is the timing. **The section you are reading had just been written — about this exact
failure mode — by the person who then believed the zero**, for as long as it took to notice that zero contradicted an
earlier count. Attention was not low; attention was at its maximum and pointed directly at this. A reader who takes
this for carelessness will draw the wrong lesson, so it is worth saying plainly:

**Twelve instances say checks lie. The thirteenth says that knowing it is not protection.** The only thing that
worked was the mechanical rule the other twelve had already taught — prove the instrument against a deliberately
broken instance before believing what it reports. Unproven, the scanner found zero; proven, it found ten. Nothing
about the author's understanding changed in between.

The four kinds belong together because they are one blindness with different signs, and they fail in four different
ways:

> **A false green is believed. A false red is investigated. A false attribution is investigated in the wrong place.
> A false agreement closes an open question.**

The last is the only one that cannot be noticed afterwards, **because a settled question stops being looked at** —
and it is the one that was aimed, deliberately, at auditing whether another check had lied. An instrument used as
arbiter needs more proof than the instruments it judges, not less.

The rule each direction re-earns, stated so it can be followed rather than agreed with: **prove the instrument
against a deliberately wrong instance before believing it**, and for anything comparative, **a comparison is only as
good as a demonstration that its inputs can differ.** Two practices fall out: **print both inputs, never only their
verdict** — which is literally what saved one of these — and **never read a truncated output as a total.**

**Three independent instances now support the claim in its strongest form, and the document should refuse the
comfortable reading.** It is tempting to conclude that careful people avoid these. The evidence says otherwise:

| What the person had going for them | Instance | Enough? |
|---|---|---|
| **Knew** the failure mode in detail | the link scanner reporting zero | **No** |
| Had **just written the section about it**, minutes before | the same scanner | **No** |
| Was **actively hunting an instance of it**, twice in one investigation | the `nextest` count, then the identical tails | **No** |

Knowing, having just articulated, and actively hunting are each insufficient. **Only not truncating, and only proving
the instrument, were sufficient.** The claim is about mechanism, not diligence, and it is the most strongly supported
thing in this report. A false red is loud and gets investigated; a false green is silent and gets believed; a false attribution is
loud *in the wrong place*, which is worse than either, because the investigation it provokes is aimed at innocent
code.

The cleanest specimen cost nothing and says the most. `npx vitest run | grep FAIL` printed nothing, twice. Read as
output it said every test passed. It was a **startup error** — `rolldown`'s native binding was missing, so no test
had run at all. The grep was correct. The pipeline was correct. `vitest` itself exited 1, which a later check
confirmed. Nothing anywhere was wrong except the inference drawn from silence.

| # | Where | What it printed | What it meant |
|---|---|---|---|
| 1 | `npx vitest run \| grep FAIL` | nothing, twice | no test had run; a startup error |
| 2 | The post-publish Maven consumer check | exit 0 | the classpath was empty; it proved nothing about any artefact |
| 3 | The register check | a pass | it could only ever see Python; three languages were never looked at |
| 4 | A mutation sweep | `SURVIVED` | the test class it needed was missing, so no mutant could be killed |
| 5 | A gate's arithmetic | an empty line | `bc` was not in the image; the comparison it guarded always "passed" |
| 6 | `grep --include=*.$ext` | no matches | the variable never expanded; the absence it "proved" was about to become a finding that the TypeScript SDK never sets `client_request_id`, which it does at `call.ts:147` and `raw-call.ts:83` |
| 7 | `check-licenses.mjs` on an empty listing | `0 shipped packages, every licence permitted`, exit 0 | nothing examined — and the count was printed beside the verdict that ignored it |
| 8 | `check-coverage.py` on a report with no file | `every file is fully covered`, exit 0 | nothing measured |
| 9 | The conformance runner, on an end the client wrote that no step read | a pass | `README:106` and ADR 0922 had always said this must fail; the runner was out of step with both, so the scenarios could not enforce what the documents required |
| 10 | A notification missing from the new `began` counter | — | **caught before it was written**, see below |
| 11 | A broken-link scan over the merged tree | `0 broken` | `xargs -I{}` inside a nested `sh -c` never substituted; a proven scanner found ten |
| 12 | `nextest list` counted on two tips, to audit a suspected lost-test gap | `0` and `0` | the pattern matched nothing in either; as a comparison it read `0 == 0`, "the tips agree" |
| 13 | the second attempt at the same audit, comparing `tail -40` per tip | two byte-identical tails | identical tails say nothing about totals; truncation, already catalogued four times this milestone |

**The eighth is the argument that vigilance is not a control.** A test in the *new licence suite* — written
specifically to fix this class of bug, by an author who had just produced two red-first fixes for it — **passed on
its first run before the script could read the listing it was handed**, because the script ignored the argument, read
the real `npm ls`, and the real listing happens to hold exactly the two packages that case names. Looking straight at
the problem was not enough. The defences have to be mechanical:

- **Count what was examined and fail on zero.** `40 files, exit 0` cannot be confused with finding no files.
- **Prove a negative could have been positive.** An absence found by a search is only as good as evidence the search
  could have found the thing.
- **Make a missing tool an error, not a silence.**

Two honest clearings belong next to the finding, because they are what make the rest credible. `npx vitest run`
**does** exit 1 on a startup error, so `npm run ready` would have caught instance 1 — the hazard was purely in the
ad-hoc pipeline, which is why it is the cleanest specimen and not merely one more. And `pipefail` was **deliberately
not added** to the nine SDK shell scripts: they are `#!/usr/bin/env sh` and it would break under `dash`. A rule
declined with a reason is worth more than a rule applied everywhere.

## What the branch delivers

TypeScript, Python and Java SDKs beside the Rust one; a protocol conformance suite no language owns, played against
each port's driver; a cross-language matrix; test kits; the codegen plugin's three new language templates; and the
packaging and publication path for all four.

## What was measured

Every figure here was run. The tip is named because this tree is shared and the tip moves.

| What | Result | Tip |
|---|---|---|
| TypeScript gate, from cold (`npm run ready`) | **exit 0** — 1836 unit, 33 conformance-driver, 6 check, 2 golden tests; licences over 2 shipped packages | `efc4ce405` for `sdks/ts/**` |
| Python gate, from cold (`./ready.sh`) | **exit 0** — 1657 passed, coverage 100% over 66 files | `efc4ce405` for `sdks/python/**` |
| Rust gate (`just ready`) | **exit 0** in its own `CARGO_TARGET_DIR` | `251843db7` |
| Conformance suite, TypeScript driver | **125 played, 0 failed** | `701c3bb68` for `sdks/**` |
| Conformance suite, Python driver | **125 played, 0 failed** | `701c3bb68` for `sdks/**` |
| Conformance suite, Rust driver | 123/123 **[PENDING: restate on the merged tip]** | — |
| Conformance suite, Java driver | **[PENDING — 9d]** | — |
| Cross-language matrix | **[PENDING: restate on the merged tip]** | — |
| `xtask` workflow tests | 50 of 50; 134 of 134 for the package | `efc4ce405` |
| `ostrel-codegen` + `ostrel-sdk-conformance` on the merged tip | **633 tests collected**, with `--all-features` | `99d0db2f1` |

**Per port, how many times each suite was played:** TypeScript and Python each played the 125 scenarios twice after
the last change to their drivers, and once more after the `Executed` fix — **[PENDING: final tally on the merged
tip]**. Rust and Java **[PENDING — 9d]**.

**On that 633, because the number has a trap in it.** `ostrel-codegen` keeps **thirteen** tests behind an optional
feature — `prost-build = ["dep:prost-build"]`, its `service_generator` module gated at `lib.rs:20`, with `docs.rs`
configured `all-features = true`. A run without `--all-features` collects **620** and says so nowhere: it is not a
wrong number, it is a number **measuring less than it appears to**, which is the same family as everything in the
table above. The honest statement is therefore the full one: *the two crates hold 633 tests, thirteen of them behind
`prost-build`, and a verification that does not pass `--all-features` does not see them.*

Checked rather than assumed, two ways. `just test` passes `--all-features` (`justfile:26`), as do `test-crate`,
`conformance`, `e2e` and `coverage` — **so a green gate covers 633 and not 620**; the single default-feature run is
`--package ostrel`, the binary, deliberately. And the thirteen were corroborated without spending a build slot:
`service_generator/mod_test.rs` contains exactly thirteen `#[test]` functions, which is a git-only count that cannot
be wrong about the feature that hides them.

**How the merge question was settled is worth more than its answer**, because it is the fourteenth instance's lesson
applied one tick later. Both tips first collected the same 620 with *identical* md5s — the false-agreement shape
exactly — and equality was **not accepted until the comparison had been shown capable of showing a difference**:
`cargo-run.sh` mounts a separate tree and target volume per worktree, so the two runs genuinely read different
sources, and a git-only function-name check **demonstrated its own sensitivity first** — merge-base 629 names → tip
643, the +14 naming precisely the new tests. Only then did identical function sets, plus an empty
`git diff --stat` for both crates, mean what they appeared to. **Equality accepted only after a sensitivity check,
with the sensitivity check run on the comparison itself rather than on the thing compared.** No tests went missing.

### Evidence worth reading rather than counting

- **The half-close/reset defect.** `README:56` claimed the last message arrives "in every run and whichever order the
  two frames arrived in". That was **false**. The first attempt to show it was *ambiguous* — the client discards
  queued DATA on `send_reset`, so the data may never have been sent — and the confound was removed **by
  construction**, not by repetition: a byte-level proxy forwards until it sees the client end its half, holds that
  frame (**the test waits on the proxy, not on a timer**) and writes it with `RST_STREAM` in one write. Without the
  fix the last message was **lost outright**, not merely mis-ordered. With it: `half-closed, then reset (CANCEL)`,
  `hello` readable, 20 of 20. The claim is now true and proven.
- **`Executed` in TypeScript.** Three values where the wire has four: `EXECUTED_UNSPECIFIED`, and every unrecognised
  number, folded into `unknown`. Those are different claims to a caller — *the node said nothing* versus *the node
  says the handler may have run* — and it is the second that forbids repeating a call of an at-most-once op. Found by
  **reading** the three ports against the proto, because the suite cannot reach it (below).
- **Ten fixtures that were lying.** The `Executed` fix touched ten stand-in nodes that omitted `executed` on an
  outcome §12.5 says a node always sets. They passed **only because the SDK papered over the omission**: the leniency
  in the implementation is what let the test data be wrong, and the wrongness was invisible for exactly as long as the
  leniency was. The proof that the fixtures lied rather than the assertions is that two expectations had to move from
  `'unknown'` to `'no'` once the stand-ins sent what the spec requires. Rust and Python had been sending
  `executed=NO` for a pre-acceptance end all along.

### Four ports agreed on a word and disagreed on its meaning

`began` is the conformance harness's count of the timers an SDK arms. The four drivers counted it at **four different
instants**: Java and TypeScript at the timer's **creation**, Rust at its **first poll**, Python at its **first
await**. A count taken at the first poll moves with executor scheduling — Rust's own instrumented run split 1-in-14
against 2-in-1 — so it cannot be asserted on at all.

The scenario was correct. The SDKs were correct. **The harness's definition was the defect**, and it had been hiding
behind a word all four ports used confidently. `PROTOCOL.md`'s `began: n` row already said timers are "begun in all,
whether they are asleep, ended or dropped", so the ruling — **count at creation everywhere** — makes the row's
existing meaning explicit rather than defining anything new; two drivers were quietly inconsistent with it. The cost
is stated in the ruling's own ADR: a timer armed and immediately dropped now counts, so `began` is no longer evidence
that a timer was *used*.

**125 green scenarios never noticed**, on any port, for the whole milestone — which is the same blindness as the
`Executed` divergence and the same reason: the suite agrees with itself.

The Python half is in this branch (`12bccaa8d`): counted in `_Timer.__init__`, for both `began` and
`began_since_advance`. **Stated precisely, because it matters:** what is established is that Python counted at the
first await and now counts at the arming. **That Python diverged for the same reason as Rust — a timer created and
never polled — is a hypothesis, not a fact**: 9d's instrument has not been run on Python, and 9d's `began: 2`
scenario and the `begun` command row are not on this tip, so the 15-play probe cannot be run here.
**[PENDING: the probe, after 9d merges. If Python turns out to diverge for a different reason, that is a finding of
its own and belongs here.]**

What the change was held to meanwhile: Python conformance **125 played, 0 failed**, including
`an_invocation_with_no_time_left_is_never_stopped_by_a_deadline`, which asserts that `began` for
`sdk-handler-deadline` is **absent**. That is the assertion a counting change could most easily have broken, and it
still holds — so the SDK genuinely arms no deadline timer there. A result, not a passing test.

### The two findings from the `began` fix, which are better than the fix

**A test of ours produced a false attribution.** The first version armed its timer through `Time.sleep_until`, which
is a **coroutine**, so `_Timer.__init__` never ran — and the un-awaited coroutine was garbage-collected **during a
later test**, where `filterwarnings = ["error"]` turned it into a failure of `test_moment_sums.py`, a file the change
had not touched. For several minutes the counter change looked like a regression it was not. A test that fails
somewhere other than where the defect is, is the hardest kind to reason about, and this one was manufactured by the
test itself rather than by the code. The fix is that the test arms through the clock's own `sleep_until`, which is
the seam the SDK actually calls; the lesson is that `filterwarnings = ["error"]` plus a leaked awaitable turns one
test's carelessness into another test's red.

**A check that could not fail was caught before it was written** — the only one all day, and the most encouraging
line in this report. With `began` counted at the arming, a timer nothing awaits makes nothing else happen, so an ask
already blocked on `begun` would never be woken. The test for that would have armed the timer, waited, and passed by
**re-reading the count afterwards** — proving the count and never the notification, and unable to fail if the
notification were removed. `ManualClock.watching()` exists so the test can order on *the ask being registered*, which
makes the notification the thing under test. Every other instance in this report was found after the fact; this one
was seen coming.

## Retractions and prediction tallies

Kept in, because a report that only records its hits is not evidence of anything.

- **The load arm was decoration.** `nproc` is 12; `load=4` is four busy loops on twelve cores. Measured: Python 15 s
  at load 0 against 17 s at load 4 over 40 plays — **~13%, noise**. So every `load=4` arm in this milestone is **a
  second sample of the unloaded case, not a second condition**; read "160 plays at load 0 and 4" as *160 plays under
  one condition*. **What survives:** the fix evidence — `began: n` 11/30 → 0/30, and the first race 4/20 → 0/30 —
  because like-for-like before-and-after is exactly what those comparisons need. **What does not:** the claim of
  having tested under load, which was never earned. *A condition you never measured is a condition you did not test;*
  the knob passed as a second condition all milestone because it had a name and a number.
**Three retractions, stated rather than quietly corrected.** The load arm below; the figure of 15 broken links,
corrected to one introduced; and the `armed: n` mechanism. A retraction stated plainly beats a number silently
amended, and three of them are evidence that the measurements are honest, not evidence that they were sloppy — each
one was found by re-running something that had already been reported.

**Three calibration tallies, which should be read against each other rather than averaged**, because they were
earned in different ways and only one of them is worth much:

| Whose | Tally | How the predictions were settled |
|---|---|---|
| 9e | **five misses of six** | mostly by reading |
| 9d | predicted 123, measured **122**; and predicted its fix would leave **0–1 failures of 30**, where the outcome was **30 of 30 failing** at a different step | measured, and the second is plainly wrong rather than merely off |
| The harness fixer | **5 of 6 right, one understated, one plainly wrong** | **every one run rather than read** |

The fixer's is the most informative of the three and the body should not flatten it into an average. A tally of
predictions settled by *running* says something about the predictor; a tally settled by reading mostly says that
reading is easy to be confident about. Its one understatement is the half-close defect — **it was right that the
defect existed and too kind about its severity**: the message is **lost**, not reordered. Averaging a well-earned 5
of 6 with a poorly-earned 5 of 6 would discard exactly the distinction that makes either number mean anything.

## Limits — what this branch does not prove

Together, not scattered, because each one is a sentence a reader might otherwise take for coverage:

1. **No job of this branch has ever run on GitHub.** Every gate quoted above ran locally in the dev image. CI is
   **[PENDING: the maintainer's push]**.
2. **The publication path has met only stand-ins**, beyond `npm publish --dry-run`. Packages are built as their
   registries would hold them, their contents checked, and each installed into a clean consumer that **loads** it —
   no consumer of any language **calls an operation** from an installed package.
3. **Maven Central has never served an `io.github.naharoo` artefact.** The coordinate is unproven in the only place
   that can prove it.
4. **The Portal's treatment of an unsigned `maven-metadata.xml` is now unanswerable**, because the bundle no longer
   contains one. The question was open and is now unaskable rather than answered.
5. **The six-area review was a reading, not a run.** Its findings are sound as readings and were re-verified
   individually; none of them is a measurement.
6. **The parity audit of the SDKs was read, not run** — five areas, with the one divergence found and fixed, and
   wire ordering read in full across eight rules and three ports with no divergence. Read, at `2453c0c34`.
7. **Five earlier "absent" claims were re-checked and all held** — but the honest verdict is that *they held by luck
   until they were checked*.

## Normative text changed

The maintainer's to accept or reverse. Not buried.

### 1. `docs/spec/31-milestones.md` — the runtime floors and what a pull request can prove

Four changes in one paragraph pair:

| Before | After |
|---|---|
| `TypeScript (Node 20) and Python 3.10` | `Node 22` and `Python 3.11`, citing ADR 0906 |
| `(6) all four packages install from their registries at one version and run M1's first acceptance criterion.` *(and nothing further)* | the same clause, **plus**: "Clauses (5) and (6) name the released image and the real registries, which exist only once the maintainer has pushed the first tag: every pull request proves them up to there, by building the image of the commit, **by dry runs of each publication and by installing each artefact into a clean consumer that loads it**, and the first tag proves the rest" |
| `a test kit per language` | `container-based test kits for Java, TypeScript and Python; the Rust test kit links the whole node and stays in the repository, unpublished` (ADR 0908) |
| packages unnamed | named: the Rust crates `ostrel-gateway-proto`, `ostrel-sdk`, `ostrel-codegen`, with `ostrel-proto` split so the internal records stay unpublished; `io.github.naharoo:ostrel-sdk`; `@naharoo/ostrel-sdk`; `ostrel` |

The second row is the one to read closely: it **narrows** what a pull request is claimed to prove, to exactly what the
repository does. The local-registry claim it used to imply is struck in **ADR 0904** — whose own text now says the
first version "claimed three proofs that no code in the repository performs", and whose **title still contains the
struck claim** ("…by dry runs and a local registry on every pull request"), since an ADR filename is permanent. Each
struck proof became a sized row in `docs/DEFERRED.md`.

### 2. `docs/spec/12-outcomes.md` §12.5 — what a caller concludes from `EXECUTED_UNSPECIFIED`

**Before:** silence. The section assigned NO/YES/UNKNOWN per attempt and said nothing about the fourth wire value.
That silence was the actual defect: three ports each made a defensible, different choice because nothing told them
which.

**After, added:** a node that keeps the section never sends `EXECUTED_UNSPECIFIED` in a `Final`, so a caller reads it
only from a node that does not, or from one whose enum has grown a value this SDK does not know; **an SDK reports both
as `EXECUTED_UNSPECIFIED` and neither as UNKNOWN**, because UNSPECIFIED is the absence of an answer while UNKNOWN is
the node answering that the handler may have run — and it is that answer, not the absence, which says a call of an
at-most-once op must not be repeated. An SDK that folds them makes a claim on the node's behalf that the node did not
make, and silently turns a call the caller could have repeated into one it believes it cannot. Marked `[SD]`.

### 3. `docs/spec/30-sdks-codegen.md` §30.8 — the camel-collision refusal, and a rationale that was wrong

Both texts read from the repository, the before from `bd3f0e0e4` because the tip no longer holds it.

**Before** — "The plugin refuses, **for every language**, a contract with two fields of one message whose camel-cased
names are the same although `protoc` accepts it (`v2key` with `v2_key`, `order_id` with `orderID`, `foo` with
`Foo`) … **The names collide in the generated accessors and properties**, and code that does not compile is worse
than a refused contract".

**After** — "The plugin refuses, **for every language and in every syntax**, … **The camel-case name is protobuf's
own: the underscores dropped and the rest compared without case, which the descriptor pool enforces for proto3 and
the plugin for every syntax. Where the names collide in the generated accessors `protoc` tells them apart by
appending the field number (`getV2Key1`, `getV2Key2`), which a stub cannot name**, and code that does not compile is
worse than a refused contract".

Three changes, two of them normative:

1. **The scope widens.** "In every syntax" means **no proto3 contract that was accepted becomes refused, but a
   **proto2** contract that was accepted now is.** That is a behaviour change, free under the no-users decision, and
   it is the part the maintainer is actually being asked to accept.
2. **The rule is now defined.** Before, "camel-cased names are the same" was whatever the descriptor pool happened to
   do; now the text states it — underscores dropped, the rest compared without case — so a reader can apply it
   without running `protoc`.
3. **A false rationale is removed.** The old text said the names "collide in the generated accessors", and offered
   `order_id` with `orderID` as an example. **`protoc` accepts that pair and Java generates distinct accessors for
   it**, so the stated reason was not the real one. The real one is that where accessors *do* collide, `protoc`
   disambiguates by appending the field number — `getV2Key1`, `getV2Key2` — which a generated stub cannot name.

The reasoning inside a `[SD]` clause was checked against the tool rather than taken on trust, which is the same
discipline as the rest of this branch applied to prose.

### 4. `sdks/conformance/vocabulary.md` — **a contradiction still live on this branch**

The vocabulary says, at line 6, that an argument a command does not list **"is ignored"**. Both the TypeScript and
Python drivers now **refuse** it, with kind `argument` and a message naming the argument and the command — a change
made because a lenient reader makes a malformed input undetectable, which is this branch's whole subject.

**As of the merged tip `99d0db2f1` the normative text and two of the implementations disagree** — the
sentence is unchanged by the merge, verified at `vocabulary.md:6`. The vocabulary text is 9d's to
change, and the refusal's exact shape is 9d's decision; this is recorded as an action, not a defect of the drivers.
**[PENDING — 9d: the sentence, and the wording reconciled across all four ports.]** Rule 8 is not satisfied until it
lands.

### Not normative, but the same pattern a fourth time

`TimeSource.sleep_until` in `sdks/python/src/ostrel/timing.py` documented a lazy wait as one where "nothing is
registered, announced **or counted** before it is first awaited" — which was the old counting behaviour stated as a
contract. It now says what laziness is (nothing registered with the source, nothing announced to its watchers) and
where an arming is counted.

That makes **four places this milestone where text described behaviour the code no longer had, or never had**:
`vocabulary.md`'s "ignored", §31's unqualified clause 6, §30.8's wrong rationale, and this docstring. Three are
normative and one is not, but the pattern is the point and it is the same as the checks that could not fail: **a
document is an assertion, and an assertion nobody re-reads against the code decays silently.** Rule 8 exists for
exactly this, and it was not enough on its own.

**And the Java refusal surface is the same pattern inverted**, which is worth seeing beside these four rather than
filed under to-dos. These are *text asserting behaviour the code lacks*; that is **code discarding structure its
reader needs** — `code`, `nodeMessage`, `contract` and `group` each written into a sentence and dropped. Both are
places where something true stops being **checkable**, and no suite can see either, for the same reason in both
directions: a sentence that reads correctly to a scenario is indistinguishable from one assembled out of fields a
caller can still reach. The full specification is below and at `.brief/java-serve-exception-parity.md`.

## New dependencies, with reasons

The repository requires every new dependency listed for the maintainer's approval.

**Rust:** none added to `[workspace.dependencies]`. The crate list grew by `ostrel-gateway-proto` and `ostrel-values`,
both new crates of this repository, from splitting `ostrel-proto` so the internal records stay unpublished (ADR 0908).

**TypeScript** — `sdks/ts/packages/sdk`, what ships:

| Dependency | Version | Why |
|---|---|---|
| `@bufbuild/protobuf` | 2.17.0 | the protobuf runtime the generated wire messages need; `protoc-gen-es` is its generator |
| `@opentelemetry/api` | 1.10.0 | the trace context the SDK propagates; API only, no SDK, so a host supplies the implementation |

Build and test only, not shipped: `@bufbuild/protoc-gen-es`, `typescript`, `typescript-eslint`, `eslint`,
`@eslint/js`, `prettier`, `vitest`, `@vitest/coverage-v8`, `@types/node`. `@naharoo/ostrel-testkit` depends only on
`@naharoo/ostrel-sdk`.

**Python** — `sdks/python`, what ships: `cryptography>=43` (signs `private_key_jwt` assertions), `h2>=4.1,<5` (the
HTTP/2 the gateway protocol runs on), `opentelemetry-api>=1.28,<2` (trace context, API only), `protobuf>=5.28.3,<8`
(the generated modules' runtime). The `testkit` extra adds `testcontainers>=4.13,<5`. Build and test only:
`coverage`, `mypy`, `opentelemetry-sdk`, `pytest`, `pytest-cov`, `ruff`, `types-protobuf`.

**Java** — `sdks/java/ostrel-sdk` ships with **no runtime dependencies at all**. Build and test only: `junit-bom`
6.1.3, `error_prone_core` 2.54.0, JaCoCo 0.8.16, google-java-format 2.0.0. **[PENDING — 9d: `protobuf-java`, which
the Maven consumer check was fixed in anticipation of; list it here with its reason when it lands.]**

Every licence is permitted by `deny.toml` and by each language's own licence check, each of which now refuses to pass
on an empty set.

## Deferred, sized — and what was closed by decision instead

A question measured and closed becomes an ADR. Work identified and not done becomes a row in `docs/DEFERRED.md`. The
distinction is deliberate and the rows say what is missing, why it waits, who takes it and what waiting costs.

**Deferred (rows added):**

1. **A consumer that makes a call.** No consumer of any language calls an operation from an installed package; all
   four resolve, install and import. Sized: a day per language, plus the node a consumer talks to.
2. **A local crates registry.** Nothing installs a `.crate` into a clean consumer. Sized: half a day.
3. **A scenario that drives a node the spec forbids.** The suite's node is a stand-in a scenario writes frame by
   frame, and every frame it can write is one a conformant node sends — so where the ports differ in reading a frame
   **no conformant node produces**, the suite agrees with itself and says nothing. This is **unreachable by
   construction, not missed by oversight**, and it is how the `Executed` divergence survived 125 passing scenarios on
   every port for the whole milestone. It covers every enum the four ports decode, and the face needing no
   misbehaviour is forward compatibility: the day a value is added to one of those enums, four SDKs will read it and
   nothing compares how. Sized: a day for the vocabulary and runner — the vocabulary names enum values by the proto's
   names, so a number the proto has no name for **cannot be written today** — plus a pass over each enum to decide
   the right reading before it can be asserted. Owner: the milestone that next changes a wire enum.
4. **TypeScript matrix cells**, a named and sized deferral with its reason rewritten this milestone.

**Closed by decision, not deferred:** the `asleep` zero-advance question (measured: 0 failures of 40 across all four
port-and-load configurations, and settled by a never-arms mutant); `Executed`'s representation, which the ruling
resolved in favour of modelling all four wire values and writing the missing spec sentence rather than aligning code
alone.

## The Java refusal surface, specified and blocked

The Java SDK on this branch is a **four-file skeleton** and holds no `ServeException`; the real one, 271 Java files,
arrives with 9d. So this fix is **sequenced after that merge and before the final gate**, and was not independent of
it as had been assumed.

Reading 9d's `ServeException` against TypeScript's `ServeError` — **read, not run** — the gap is **four accessors,
not one**: `code`, `nodeMessage`, `contract` and `group`. Every one is data the constructor already holds and
concatenates into prose, then drops:

```java
static ServeException refused(RpcCode code, String message) {
  return new ServeException(
      Kind.REFUSED, "the node refused the session " + code + ": " + message, null, null, List.of());
}
```

A caller needing any of the four must **take the sentence apart**, which is precisely what the TypeScript field's own
documentation forbids. The name must be `nodeMessage()` and not `message`, for the same reason as in JavaScript:
`Throwable.getMessage()` already owns the prose, so the divergence is the host language's rather than ours. The full
specification, with the two red tests it needs and the requirement that every existing sentence stays byte-identical
because scenarios assert them, is at `.brief/java-serve-exception-parity.md`.

It is an instance of this milestone's pattern pointing the other way: the three text-lagging-code findings are text
asserting behaviour the code lacks; this is **code discarding structure its reader needs**. Both are places where
something true stops being checkable, and the suite sees neither — a sentence that reads correctly to a scenario is
indistinguishable from one built from fields a caller can still reach.

## Observations for other owners

Neither is work this PR owes.

- **The node's startup contract.** The one wait in either SDK that orders on time is the testkit readiness probe:
  25 ms sampling, within 30 s. It stays, and it is justified — **no passing path depends on the duration** (a node
  ready in a millisecond passes on the first probe; the 30 s is reached only by a node that never becomes ready, where
  it fails naming the URL and the bound), and 25 ms is a sampling interval rather than a guess. The real fix is not in
  the SDKs: the node already prints the ports it bound, and both testkits wait on that line as a condition. If it
  printed a **readiness** line the same way, the probe would go and the last time-ordered wait in either SDK would
  become a condition.
- **`build-npm.sh` contains the literal `npm publish --dry-run`**, run by an ungated job. Deliberate and
  credential-free, but anyone auditing publication by grepping for `npm publish` will hit it, and the workflow test's
  `WRITES` list does not look inside scripts, by design.

## The merged tip, checked rather than assumed

`99d0db2f1` is a true merge of `bd3f0e0e4` and `2f860be55`, both parents confirmed from the commit object. The one
conflict was the predictable one — `docs/adr/README.md`, where both branches appended rows at the same point —
resolved by keeping both sides in numeric order.

**The ADR index, by count rather than by the absence of conflict markers:**

| Check | Result |
|---|---|
| Rows naming an ADR | **782** |
| Files on disk | **782** |
| Rows resolving to no file | 13, **every one a deliberate `Never assigned: the number was skipped, and numbers are never reused` placeholder with `n/a` for a link** — the identical set exists on `master` |
| Files with no row | none |
| Duplicates | none |
| Numeric order | holds |

The reconciliation is worth stating so nobody re-derives it later and thinks the index grew wrong: a naive count of
rows beginning with a four-digit number gives **795**, which is 782 ADRs plus the 13 placeholders.

**Broken intra-repository links**, scanned with a resolver that normalises `../` and was first proven against a
deliberately broken link, run over `master` and the tip by the same method:

- `master`: **9 broken** — slug drift in old ADR cross-references, one spec file renamed, and the template's
  intentional `NNNN-title.md`.
- this tip: **10 broken**.
- **Introduced by this branch: exactly one** — ADR 1000 → 0960, the Java record, which arrives with 9d.

An earlier figure of 15 in this branch's notes was wrong, as was the zero mentioned above; this is the number from the
proven scanner.

**That `master` carries nine broken links of its own matters for how the tenth should be read**: the one this branch
adds is not noise against a clean baseline, and the nine are a follow-up the maintainer may take or leave — they are
slug drift from before this milestone and none of them is ours. Repairing them here would have mixed an unrelated
sweep into a branch that is already large.

**The ADR renumber:** the harness fixer's three records moved 1045–1047 → **1027–1029**, by `git mv`, so the diff
reads as three renames (`R097`, `R098`, `R098`). The reason is cost, not precedence: 9d already holds 1045 and 1048
and is cited for them across several documents and a measurement write-up, while the fixer's numbers were cited only
within its own branch. Files, index rows, status lines and the spec citation all moved with them, and **no tracked
document cites 1045–1047 any more** — verified. The one honest exception, which the renumber commit states itself
rather than leaving to be discovered: **the commit bodies that landed those ADRs still name the old numbers.** The
branch was unpushed and history could have been rewritten; it was not, on the grounds that history is no place to
correct a number. Any claim that every reference was updated must carry that exception.

## Housekeeping a reviewer should know

- The `coverage` job is `continue-on-error: true` and now carries a comment saying why: `just coverage` writes
  `lcov.info` and a summary and **asserts no threshold**, while the tests it runs are a gate in `test`. The comment
  names the trap rather than only the reason — **an assertion added to `just coverage` is inert until the flag is
  removed**, and a failing run skips the artefact upload while the workflow stays green.
- `just release-scripts` names its test scripts explicitly, so the new Maven-consumer cases live inside
  `check-published-test.sh`. A rename or a split is wanted next time someone is in the `justfile`; nothing is untested
  because of it.
- The six area reviews are committed at `.brief/review-area/*.md`. They previously existed **only** under `TMPDIR`
  while documents cited their paths as durable, and one path was recorded wrongly, which sent another agent searching
  the tree and concluding the review did not exist. *A path recorded in a document is a claim like any other, and an
  unverified one is how evidence disappears quietly.*

## Still pending

| Item | Owner | Blocks |
|---|---|---|
| The Rust/Java scenario that passes on Java and fails 11 of 12 on Rust | 9d | the Java conformance figure |
| Java refusal-surface parity — **four** accessors, not one: `code`, `nodeMessage`, `contract`, `group` | this branch, after 9d merges | — |
| `ready-java` from cold | 9d | the Java gate figure |
| ADR 1000 → 0960, the one broken link this branch introduced | this branch, after 9d merges | the link scan |
| The vocabulary's "ignored" sentence | 9d | rule 8 |
| The `began` ruling's ADR | 9d | the normative-text list |
| The `began: 2` 15-play probe on Python | this branch, after 9d merges | the hypothesis above |
| Final cold gates on the merged tip | this branch | the measurement table |
| CI | the maintainer's push | limit 1 |

**A note on the 11-of-12 split, offered without having looked at 9d's code:** a race produces a spread; a
disagreement about meaning produces almost-always-fails with the odd pass from scheduling. A probe reading
`began.sdk-keepalive-silence` as 1 is as easily "the drivers count that name differently" as "the SDK arms one
fewer" — and if the four drivers do not mean the same thing by `began` for that name, the scenario and the SDK are
both innocent and the defect is in the harness.
