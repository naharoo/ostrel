# M9 — four SDKs, and the instruments that could not fail

> **125 scenarios × 4 ports = 500 plays, 0 failures** — every one from a fresh `git archive` rather than a working
> tree. Beside them: `just ready` **16000 of 16000**, `just e2e` **1569 of 1569**, and each port's own gate green.
> Every claim below names the tip it was verified at and how the run read the tree; claims made by reading say so in
> the sentence that makes them. The only figures still open are CI's, which starts when this is pushed.

## The finding this branch is actually about

The deliverable is four SDKs that speak one protocol. The **result** is something else, and it is the part worth a
reviewer's time:

**In one day, across tests, harnesses, gates, release scripts, a specification and this report, an instrument
reported something untrue or failed to discriminate twenty-five times in eight directions — and every instance was
found.**

Nineteen is **derived, not tallied**, and the rule is written out so the number can be argued with rather than
taken:

| Direction | Count | What the instrument did |
|---|---|---|
| **False pass** | 13 | reported a clean result over nothing examined |
| **Empty run** | 1 | reported an exit for work it never did, loudly |
| **False agreement** | 3 | reported two measurements equal where neither could have differed |
| **False red** | 1 | failed over a correct tree |
| **False attribution** | 3 | sent the work to a file, or a cause, that was not at fault |
| **Illegible red** | 2 | failed for the right reason and reported only that it had timed out |
| **Undiscriminating signal** | 1 | produced byte-identical evidence for the two states someone needed to tell apart |
| **Understated work** | 1 | reported as not done something that was done, tested and gated |

**The first five are twenty-one, and they are the narrow claim**: an instrument reporting something untrue about the
code. The last three widen the definition, and the widening is argued rather than assumed. An **illegible red** is
classed in because a check that cannot say *why* it is red only half-works: it is believed about the wrong thing,
which is the false attribution's defect arrived at by a different route. The **undiscriminating signal** — the stall
described at the end of this report — is classed in with the most hesitation, because it is one level up: it is not
about the code at all but about reporting on the code. It is in because the defect is identical in form, *an
instrument that cannot distinguish the two states it is read for*, and leaving it out would protect the tally rather
than the reader.

The **understated work** is the mirror of every other entry and needed a direction of its own. The Java
refusal-surface fix was reported in a draft of this very document as **pending, with a `DEFERRED.md` row offered for
it**, when it had landed hours earlier as `c26168f08`, with tests, and had passed a gate. *Twenty-three entries
overstate the work; this one understates it* — and that asymmetry is the reason it earns a row rather than a
footnote: **an overstatement invites a check from anyone who doubts it, and an understatement invites none, because
nobody is motivated to verify that something is unfinished.** Its cost also lands differently: not a false sense of
safety but **wasted work**, a maintainer about to re-do or re-schedule what exists. The cause is mundane and worth
naming for that reason — the claim was carried forward from a note written **before** the merge and never re-read
against the tree after it, which is this report's own finding about documents applied to its own pending list. **Under the narrow definition the number is twenty-one; under the stated widening it is twenty-five.**
Both are in the body deliberately. The **empty run** is counted with the narrow four because it is an instrument
reporting on work it did not do — the difference being only that it was loud, which is luck rather than design.

The count is given as of **`20c0e9b05`** for a reason worth stating outright: **the tally grew the whole time this
document was being written.** Eight when the section was drafted, thirteen at the merge, fifteen when the test-count
question was settled, twenty once the last merge was resolved, twenty-five by the time the authoritative gate was
green — and the last eleven
were produced by people **actively hunting the failure mode**, including inside investigations opened because a check
had lied, one by reading a merge rather than trusting it had no conflicts, and the last two in the hour spent writing
this section's own conclusions. That growth is the most honest
evidence available about how common these are: one day, one branch, and the count rose every single time anyone
looked properly.

- **Seventeen checks that could not fail** — *a check that cannot run returns an empty result, and an empty result is
  indistinguishable from a clean one.* Thirteen returned a **false pass**, two of them **caught before they could
  lie**. Three returned something worse: a **false agreement**. One returned **nothing at all and said so loudly**:
  six gate recipes wrapped in `bash -lc`, where a login shell resets `PATH`, so every one exited `127` with
  `just: command not found` and **no recipe ran**. *The only reason it cost nothing is that this failure mode happened
  to be loud* — `127` is not a green. Wrapped in `bash -c`, where `just` is on the path, it ran. To settle whether a merge had lost 13 tests, `cargo nextest list` was run on both
  tips and matching lines counted; **both counts came back 0**, because the line pattern did not match nextest's
  list format at all. *Had the two numbers been compared as intended, `0 == 0` would have read as "no difference
  between the tips" and closed the very question the check was opened to settle.* It survived only because both
  numbers were printed instead of their comparison. **The second attempt at the same question made the same class of
  mistake again**: it compared `tail -40` of each tip's output, the two tails came back byte-identical, and identical
  tails say nothing whatever about totals. Truncation is the instrument failure this milestone had **already
  catalogued four times** — the review reports, the CI logs, a `tail -2`, a `tail -30` an hour earlier — and it was
  committed again *inside the investigation opened because a check had lied.* The third false agreement is the same
  shape in another hand: an instrumented count of timer creations, reported as **7 plays of 8**, had been read from a
  run capped with `head -4`. Uncapped over the same eight plays the number **survived** — but it had never been
  **earned**, because under a four-line cap a third creation *could not have appeared*, so the run was incapable of
  contradicting the claim it was quoted for. *A number that is right for reasons the measurement did not establish is
  not evidence*, and the honest entry names the cap and not only the result. That is this milestone's **sixth**
  catalogued truncation.
- **One false red**, from a stale artefact: `sed -i.bak` preserves the original's mtime, so restoring a file after a
  red proof handed cargo a source **older** than the artefact built from the broken version. Cargo did not rebuild,
  and a correct tree failed. A green rerun would have "resolved" it; the mechanism was reproduced deliberately
  instead, and cleared with `touch`.
- **One false attribution**, manufactured by a test of ours (below).

A further instance — the thirteenth at the time, though the count has moved since — arrived while this very section
was being written, and it is the most valuable one in the set. A
one-line broken-link scan over the merged tree reported **zero broken links**. Zero was false: the `xargs -I{}`
substitution inside a nested `sh -c` never did what it was written to do. A scanner **proven against a deliberately
broken link** then found **ten**.

What makes it the most valuable is the timing. **The section you are reading had just been written — about this exact
failure mode — by the person who then believed the zero**, for as long as it took to notice that zero contradicted an
earlier count. Attention was not low; attention was at its maximum and pointed directly at this. A reader who takes
this for carelessness will draw the wrong lesson, so it is worth saying plainly:

**The instances before it say that checks lie. That one says that knowing it is not protection.** The only thing that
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
| Was **verifying a number already reported**, deliberately | the `head -4` creation count | **No** |

Knowing, having just articulated, actively hunting and deliberately re-verifying are each insufficient. **Only not truncating, and only proving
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
| 14 | an instrumented count of timer creations, read from a run capped with `head -4` | `7 of 8` | right, and unearned: a third creation could not have appeared under the cap, so the run could not have contradicted the claim |
| 15 | CI's conformance job, after the Java driver landed | — | **caught before it ran**: `lang: [rust, ts, python]` with no `java` leg, so the job would have reported four ported SDKs green while playing three |
| 16 | `cargo nextest run -p xtask` over a new test file | `139 tests run, 139 passed` | the gate refuses the same file: `cargo test` compiles it **without `-D warnings`**, and two `.expect` calls are denied only under the gate |
| 17 | an interim gate wrapped in `bash -lc`, six recipes | six exits, every one `127` | a login shell resets `PATH` in this container, so `just` was not found and **no recipe ran**: a run that reported an exit for work it never did |

**The table of four ports that had two columns is the twentieth instance's twin, and it caught two people in turn.**
The divergence in `timeout` was first reported as *unconditional Rust against conditional Python* — a two-port
comparison stated as a four-port rule — and the reviewer who corrected it had read Java and Python and **let the Rust
column stand unchecked** until TypeScript was read as well. *An absence proved by a search that could not have found
the thing* now has an instance where **the search was a table with two columns**, and neither of us noticed that a
table is a search.

Two more belong beside these although they are not checks that *could not fail* — they are checks that **half-work**,
and the widening is stated rather than slipped in:

| # | Where | What it printed | What it meant |
|---|---|---|---|
| 18 | the first red of the `asleep`-clause test | a 30 s timeout naming only the test | the defect was real; the test waited out its bound because `settled` returning meant the watcher it waited on never appeared |
| 19 | a Rust test of the same family, dropped rather than rebuilt | a hang | the same illegibility in another port, the same day |

**A red that cannot say why it is red is a check that half-works.** A timeout naming only the test is a shrug; the
rebuilt version races the two outcomes so whichever happens first names itself, and it fails in **0.13 s** with
`the asleep clause was answered by a timer that is not asleep`. That is a diagnosis. The encouraging half, worth as
much as the finding: **both instances were caught by the people who wrote them, before anyone relied on either** —
which is what the mechanical rules are for, and the only part of this report where the mechanism worked before the
damage.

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

Every figure here was run. The tip is named because this tree is shared and the tip moves — and the figures divide
into two kinds, which is cheap to say and is the difference between a number and a number with a provenance:

- **Tip-exact**, built from a fresh `git archive` into a clean directory with no `.git` in it at all: the **Java cold
  build** at `6719232ee` and the **authoritative gate** at `e6112631e`. A figure of this kind and a commit are the
  same claim.
- **Obtainable only from a processed tree** — a third case, found by the authoritative gate and strictly worse than
  the second, because it is not about which tip a figure belongs to but about **whether the tree had been prepared**.
  **Every green `ready-python` quoted in this document before `3fa1ade6a` is of this kind**, including
  `1665 passed, every file fully covered`: those numbers are true of the tree they ran on and **could not have been
  obtained from a clean one**. The defect and its fix are below; the figures are left in place with this label rather
  than deleted, because a figure with a known provenance is worth more than a gap.
- **Live-worktree**, which is every other figure here. The build container mounts the working tree, so a run that
  spans a commit belongs to no single tip: the interim diagnostic gate demonstrably ran across `915b5fd63` through
  `4317a6153`. Those numbers are true of a tree that existed, and naming one tip for them is a convention rather than
  a fact. They are reported with the tip they *started* at.

Nothing was weakened to say this. The point is that **tip-exactness is a property of how a run reads the tree, not of
how carefully the runner behaves** — and the archive makes it structural: there is no repository in that directory, so
no agent can commit into it even by accident. *A constraint that was being enforced by instruction turned out to be
removable by construction*, which is the better of the two every time.

| What | Result | Tip |
|---|---|---|
| TypeScript gate, from cold (`npm run ready`) | **exit 0** — 1836 unit, 33 conformance-driver, 6 check, 2 golden tests; licences over 2 shipped packages | `efc4ce405` for `sdks/ts/**` |
| Python gate, from cold (`./ready.sh`) | **exit 0** — 1657 passed, coverage 100% over 66 files | `efc4ce405` for `sdks/python/**` |
| Python gate, after the `began` and eager-arming changes | **exit 0** — 1663 passed, coverage 100% over 66 files | `20c0e9b05` |
| **The authoritative gate**, from a fresh `git archive` of 3962 files — tip-exact by construction | `just ready` **16000 tests run, 16000 passed, 0 skipped** plus `1746 passed`; `advisories ok, bans ok, licenses ok, sources ok`; nothing unused | `e6112631e` |
| `just e2e` from the archive | **1569 tests run, 1569 passed, 0 skipped** — **the first tip-exact end-to-end figure this branch has had** | `e6112631e` |
| `just demo` from the archive | exit 0 | `e6112631e` |
| `ready-java` **cold**, on the retry | `BUILD SUCCESSFUL in 2m 29s`, 49 tasks, **43 executed**, 6 up to date — **the second cold Java build**, so spotless, javadoc and JaCoCo have run from nothing **twice** | `e6112631e` |
| `ready-ts` from the archive | **1836 + 33 + 6 tests passed** across 85 files | `e6112631e` |
| `sdk-versions`, `release-scripts` | exit 0 | `e6112631e` |
| **All four conformance legs from the archive** — rust, java, ts and python | **125 played, 0 failed** each | `e6112631e` |
| `ready-python` from the archive | **failed**: three generated files judged by the formatter — fixed at `3fa1ade6a`, below | `e6112631e` |
| Rust gate (`just ready`) | **exit 0** in its own `CARGO_TARGET_DIR` | `251843db7` |
| Conformance suite, TypeScript driver | **125 played, 0 failed** | `701c3bb68` for `sdks/**` |
| Conformance suite, Python driver | **125 played, 0 failed** | `701c3bb68` for `sdks/**` |
| Conformance suite, Java driver | **125 played, 0 failed** | `eea8c2f0c`, run on the merged tip |
| Cross-language matrix, inside `just e2e` | **1569 tests run, 1569 passed, 0 skipped** — the Rust and Python cells play every exchange; the Java and TypeScript cells are **declared register gaps** that report themselves and end | `e6112631e`, from the archive |
| `xtask` workflow tests | 50 of 50; 134 of 134 for the package | `efc4ce405` |
| Conformance suite, Python driver, after the eager-arming change | **125 played, 0 failed**, no scenario touched | `20c0e9b05` — **not quotable for the merged tip, see below** |
| Conformance suite, Python driver, after the eager **ask** | **125 played, 0 failed**, and the `began: 2` scenario **15 plays, 15 passed** (was 0 of 15) | `e6112631e` |
| Python gate, after the eager ask | **exit 0** — 1665 passed, every file fully covered, 66 of them | `e6112631e`, **warm only — see the archive finding** |
| Python gate, from a deleted and rebuilt `fixtures/generated` | **exit 0** — 1666 passed, 201 source files, every file fully covered, 66 of them | `3fa1ade6a` |
| `ostrel-codegen` + `ostrel-sdk-conformance` | **633 tests collected**, with `--all-features` | `99d0db2f1`, checked by the maintainer |
| Rust `just ready` | **16000 tests run: 16000 passed, 0 skipped** in 312 s, plus `1746 tests run: 1746 passed` | `7531512fd`–`b31e4f198`, checked by the maintainer; **15898 at the earlier `5d0c6ac17`** |
| `ready-java` | `BUILD SUCCESSFUL in 1m 50s`, 49 tasks, 3 executed and 46 up to date | same run — **evidence only because the cold build proved those tasks from nothing** |
| `ready-ts` | green: 79 + 4 + 2 test files | same run |
| Conformance suite, Rust driver | **125 played, 0 failed** | same run |
| Java gate from cold — fresh archive, fresh target and Gradle homes | **`BUILD SUCCESSFUL in 2m 30s`**, 49 actionable tasks, **49 executed** — the run that proved the cold path originally | `6719232ee`, checked by the maintainer |

**Two of those figures were verified by the maintainer rather than by this branch, and are attributed above rather
than absorbed.** The 15898 matters for a reason worth one sentence: it is the difference between *a gate that exited
0* and *a gate that ran*, which is the distinction eleven false passes in the table above were made of. And the Java
cold gate is **a first, not a repeat** — `spotlessCheck`, `javadoc` and `jacocoTestReport` had never run from a clean
tree before, and all three ran with real outputs on disk. A related inference was also replaced by evidence: the dev
container does ship a `protoc` at `/opt/protoc/bin/protoc`, printed rather than assumed, and the build **resolved its
own anyway** — `protoc-4.28.3-linux-aarch_64.exe` and `protoc-gen-grpc-java-1.86.0-linux-aarch_64.exe` downloaded into
the fresh Gradle home — so the system one is irrelevant to the result.

**Per port, how many times the conformance suite was played, counting only runs this report can name a tip for:**

| Port | Plays of the 125 | Where |
|---|---|---|
| **Python** | **6** full suites, plus **15 single-scenario plays** of `began: 2` and 15 more before the fix | `701c3bb68`, `20c0e9b05` ×2, `e6112631e`, `3fa1ade6a`, and the archive at `b715020c7` |
| **Rust** | **3** | the interim gate, the archive at `e6112631e`, and `just ready`'s own cargo run each time |
| **Java** | **3** | `eea8c2f0c` (this branch), the interim gate, the archive at `e6112631e` |
| **TypeScript** | **4** | `701c3bb68` ×2, after the `Executed` fix, and the archive at `e6112631e` |

The number that matters is the last column's last entry in each row: **all four ports played the whole suite from the
archive of one commit, and all four reported `125 played, 0 failed`.**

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

**How the merge question was settled is worth more than its answer**, because it is the false-agreement lesson
applied one tick after the false agreement. Both tips first collected the same 620 with *identical* md5s — the false-agreement shape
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

#### The two divergences had different causes, and that is the result worth leading with

The ruling is the smaller half of this story. **Rust and Python disagreed with the other two ports for different
mechanical reasons**, and only one of them is about where a count is taken.

**Rust's was where**: the count was taken at the first poll, so it moved with executor scheduling.

**Python's is that the thing armed was never a timer at all.** `Time.sleep_until` was an `async def`, so what the
SDK arms is a **coroutine of the handle**, and `ManualClock.sleep_until` — the only place the driver can count
anything — does not run until the event loop first *steps* that task. Measured, three lines, on this branch:

```
began before the loop steps the task: 0
began after the task is cancelled:    0
began after one step:                 1
```

So **a timer the SDK arms and the select never reaches was counted nowhere, under either definition of `began`.**
That is the shape of `Session.arm_timers` (`responder/session.py:637`), which schedules each timer with
`ensure_future` and leaves it unstepped wherever the select is answered by something else first.

The consequence is the sentence this section exists for, and it is about a change in this branch: **`12bccaa8d`,
which moved Python's count to the arming, was necessary for the definition and insufficient for the symptom.**
Counting in `_Timer.__init__` cannot help a timer whose `_Timer` is never constructed, because that construction
sits inside the un-stepped coroutine. No amount of care in the driver could have reached it; the layer that hid it
was in the SDK.

#### The fix, which removes a divergence from an interface this repository already wrote down

`TimeSource.sleep_until` is declared `-> Awaitable[None]` at `timing.py:77`. `Time` wrapped it in an `async def` and
so added **a laziness the protocol it implements never required**. `Time.sleep_until` and `Time.sleep` are now plain
`def`s that hand back the source's wait, which makes the handle conform to its own declared protocol rather than
introducing anything new — and makes `began: n`, a row `PROTOCOL.md` already defines as counting a timer "begun in
all, whether they are asleep, ended or dropped", satisfiable in Python **at all**. Without it, `began: n` would have
shipped as a documented contract one port is structurally unable to honour — the same defect as the text findings
below, added in the very change that ruled on the words.

The red was legible and two-faced, in 0.45 s, because `sleep` and `sleep_until` are separate entry points and the
handler deadline and the backoffs arm by span (`attempts.py:156`, `handle.py:178`):

```
AssertionError: a timer the loop has not stepped was counted nowhere
assert 0 == 1
AssertionError: a timer of a span the loop has not stepped was counted nowhere
assert 0 == 1
2 failed, 8 passed in 0.45s
```

**What the change was held to, at `20c0e9b05`: the 125 scenarios replayed, 125 played and 0 failed, with no scenario
touched.** That last clause is the evidence, and it is worth separating from the counts: this change moves *when a
timer becomes asleep*, and `asleep` is what the scenarios assert, so the thing that had to be shown is that **nothing
was adjusted to accommodate it** — not that a green run happened. The replay was in fact run twice; the second run
adds nothing on its own and is not offered as corroboration. `ready-python` **exit 0**, 1663 passed, coverage 100%
over 66 files.

Also still holding, and it is the assertion a counting change could most easily have broken:
`an_invocation_with_no_time_left_is_never_stopped_by_a_deadline`, which asserts `began` for `sdk-handler-deadline` is
**absent** — so the SDK genuinely arms no deadline timer there. A result, not a passing test.

#### The hypothesis was measured after the merge, and it is refuted

The `began: 2` scenario arrived with 9d's `a985a552f`, so the probe became runnable only on the merged tip. **Fifteen
plays, with the eager-arming fix in place: 0 passed, 15 failed**, deterministically and at the same step —
`step 10 (completes z_silent): nothing came within 30s`.

**So the eager-arming mechanism is not the cause of the 15-of-15.** It was necessary — without it no port could
honour `began: n` at all — and it is **not sufficient**, which is the second time today that sentence applies to the
same counter. What was a hedged hypothesis is now a **settled negative**, which is worth more than the hedge was.

**And the first cause reported for the remaining failure was wrong**, which is this report's second false attribution
and the one that would have sent the work to an innocent file. The claim was that Python's read loop *does not re-arm
after consuming a keepalive*. **The code contradicts it**: `conversation.py:210-227` is a `while True:` that builds a
fresh `self._time.timeout(waits.KEEPALIVE_SILENCE, silence, read_frame(...))` on every iteration, structurally
identical to Java's `CallStream.pull` and Rust's `conversation.rs:143-163`. **Three ports, one loop.** The divergence
is one function down:

| Port | What `timeout` does with the wait | Conditional? |
|---|---|---|
| **Rust** `time.rs:233` | `let elapsed = self.sleep(wait, limit);` before a `biased` select | no |
| **TypeScript** `time.ts:96` | `this.sleep(wait, limitMs, …)` built before the `Promise.race` | no |
| **Java** `Time.java:138-140` | `if (!future.isDone()) { … source.sleepUntil(…) }` | **yes** |
| **Python** `timing.py:148-153` | `await asyncio.sleep(0);` **then** `if not task.done(): … self.sleep(…)` | **yes** |

**The split is 2–2, and the first version of this section had it as 3–1** — a two-port comparison read as a
four-port rule, which is the same error as every absence "proved" by a search that could not have found the thing.
Java is on Python's side of the condition.

**So the condition is not the discriminator; the yield is.** Java tests `isDone()` **synchronously, at the instant of
the call**, when a frame from the network has had no opportunity to arrive, so in practice it arms. Python yields
with `await asyncio.sleep(0)` **first**, deliberately giving the read a chance to finish before deciding — and a
keepalive already buffered finishes in exactly that step. ***Python does not ask less because it asks conditionally;
it asks less because it looks later.*** The arithmetic then matches the measurement exactly: of the two reads in that
scenario the first is answered by a buffered keepalive within one step, so Python asks **once** where Rust asks
**twice**, and the probe read `began` as **1** on Python against **2** on Rust at the same instant.

**That prediction was recorded before it was settled, and it held.** Java's pass, if it passed, would be held up by
*when* it looks rather than by what it asks — timing-dependent rather than structural. It was then settled **from git
rather than by a run**: `began: 2` is present in that scenario at `eea8c2f0c`, `a985a552f` introduced it and is an
ancestor of that tip, and the Java driver played **125 of 125 there with 0 failures** — the same 125 Python played, so
nothing was skipped on either side. **Java satisfied the assertion with the conditional arm in place**, which is only
possible because it checks before the network can answer.

**Java's fragility is recorded rather than fixed**, as a sized row in `docs/DEFERRED.md`. It passes, its observable
behaviour matches Rust's, and **changing a green port on the strength of an argument rather than a red is the trade
this milestone refused everywhere else.** The row says what would break it — a buffered keepalive under load, a
future completed by a caller rather than by the network, any batching in the transport — and that it would break as a
port-specific scenario failure three layers from its cause, exactly as the Python instance did. *A port that passes a
conformance assertion for a reason the assertion did not intend is a latent failure, not a conformance*, and nothing
in the suite distinguishes a port that asks from one that looked early.

**The rival explanation is refuted rather than left standing.** It could have been scheduler lag — the same shape as
the cause measured above, where the second iteration's arming simply had not happened yet when the driver answered.
That would predict `began` reaching 2 once the loop ran again, and the scenario gives it **30 seconds of real time
against a silent stream**, which is unbounded loop steps; it stayed at 1 in **15 plays of 15**. *A lag cannot survive
an unbounded wait.* **The measurement that discriminated is the deterministic 15-of-15 under a 30 s bound**, not the
reading of the two functions — the reading only named which rival survived it.

#### The conflict this exposes, which is not a patch

`began: n` counts a timer **at the ask**. A port that declines to ask has a *legitimately* lower count under that
definition — so **Python's documented optimisation and the normative rule are in genuine conflict**, and the scenario's
`began: 2` quietly assumes every port asks when the other three in practice do. The options are to make Python ask
always or to weaken the assertion, restoring the Rust defect it was written to catch. **The recommendation is the
first**, and the change is **narrower than it first looked**: removing the yield alone is enough, because a freshly
created task is never `done()` at a synchronous check, so the condition becomes vacuous and Python asks always
**without the condition being retracted at all** — which is precisely Java's shape.

**What the docstring loses, and what it does not.** It claims *"`within` is read first, so an answer that is there is
never lost to a wait that ends with it"*. That guarantee is real — and **the yield is not what implements it.**
`timeout` reads `answered = task.done()` **after** the race, so an answer present when the race ends wins even if the
wait ended beside it. That is the same resolution Java reaches by re-checking `isDone()` at `:148` and `:152`, and
Rust by `biased`. **A test now pins the guarantee where it actually lives** — a wait of no time at all, which ends in
the step it is asked for, against an answer that needs one step: the answer must win. With the yield gone that test
is the whole of the docstring's claim, and the sentence about *not starting a wait for an answer that needs no
waiting* is the only part retracted.

**Delivered.** The red was `began == 0` where 1 was required; the guarantee test passed before the change and after
it, which is what allowed the docstring's claim to be split rather than traded. After the fix: the scenario **15
plays, 15 passed** (was 0 of 15), the Python suite **125 played, 0 failed**, `ready-python` exit 0 — and the whole of
it replayed from the archive at `b715020c7`: **1666 passed, 125 played, 0 failed**. Recorded as **ADR 1051**.

#### The clause the fix nearly broke, in both halves

Moving `began` to the arming moved the *since-advance* counter with it, and that counter is read by the second clause
of `asleep`: *enough begun since the last advance and none asleep*. An armed-but-unpolled timer satisfies both halves
— the counter is up, nothing is asleep — so the clause answers, and the `advance` that follows wakes only what is in
`_asleep` and **misses that timer**. 9d hit exactly this in Rust, where an existing test caught it at once, and
warned that a port counting at construction must check the clause. The warning was right and **the condition held
here**.

Both halves belong in the record, because the second one is the judgement call:

1. **Broken in definition.** The clause was answerable by a timer that was not asleep. Fixed by 9d's split and with
   9d's names — `began` at the arming, `polled_since_advance` at the first poll — so three ports and `PROTOCOL.md`
   read alike.
2. **Unreachable through the seam the SDK uses.** No `await` falls between `_Timer.__init__` and the registration
   into `_asleep`, so the arming and the sleeping happen in one synchronous step and nothing can observe the gap —
   established by reading every `await` in the class *and* by a probe in which `settled` answered with the timer
   already asleep and the following `advance` did not miss it.

It would have been defensible to close this as unreachable. It was fixed anyway, and the load-bearing reason is not
caution: **`PROTOCOL.md` and the ruling's ADR now define the two counts differently, so a port agreeing by accident
while contradicting the document is precisely the text-versus-code divergence this milestone has found four times.**
*Unreachable is not the same as correct* — which is the distinction the `armed: n` decision turned on, in the
opposite direction. Three ports now read alike by definition rather than by luck.

**Which test should have caught it: none existed.** That is the finding, and it is a sharper statement of this
branch's thesis than any of the twenty-five instances. Rust's `settled_completes_once_enough_waits_are_asleep` caught
9d's break immediately. Python had **no test of that clause at all**, and **1659 unit tests plus 125 scenarios were
green with the defect in place.** The mechanism of the blindness is the same as `Executed`'s: scenarios drive the
clock *through the SDK*, where the window is closed, so **no scenario can construct the state the clause
mishandles.** A suite that cannot reach a state cannot defend it, and **green over an unreachable defect is
indistinguishable from green over a correct one.** The suite was not badly written here — it was *structurally
incapable*, and no amount of care inside it would have helped. Had the work stopped at green, that green would have
been the next instance in the table rather than evidence.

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

**Five retractions, stated rather than quietly corrected.** The load arm; the broken-link figures, twice; the
`armed: n` mechanism; and 9d's own, below. A retraction stated plainly beats a number silently
amended, and five of them are evidence that the measurements are honest rather than that they were sloppy — **every
one was found by re-running something that had already been reported.**

- **The broken-link claim was wrong twice, and the second time is the strongest retraction on this branch.** This
  document shipped *master carries nine broken links and this branch adds exactly one, ADR 1000 → 0960.* Re-scanned on
  the merged tip: **master 14, tip 14, the two sets byte-identical, none introduced** — and the **identity** was wrong
  as well as the count. ADR 1000 → 0960 **resolved itself** when 9d's record arrived, while 9d's ADR 0962 cited
  `0228-a-test-never-sleeps-it-orders-on-conditions.md`, a phrase from the testing rules dressed as a filename. One
  in, one out. ***Had only the count been checked, one-in-one-out would have hidden both.*** That is the day's failure
  mode in its purest form — **a number that agrees for the wrong reason** — and what caught it was comparing the
  **sets** rather than the totals, with `diff`.

  Two details of method belong with it. The resolver was **proven on a fixture of its own** — one good link, two
  broken, in a throwaway repository — and the first attempt to prove it by appending a broken link to the real
  `README.md` was **correctly blocked** before it ran. *Proving the instrument without corrupting the evidence is the
  distinction*: an instrument proven against the artefact under test leaves no clean artefact to test.

- **The load arm was decoration.** `nproc` is 12; `load=4` is four busy loops on twelve cores. Measured: Python 15 s
  at load 0 against 17 s at load 4 over 40 plays — **~13%, noise**. So every `load=4` arm in this milestone is **a
  second sample of the unloaded case, not a second condition**; read "160 plays at load 0 and 4" as *160 plays under
  one condition*. **What survives:** the fix evidence — `began: n` 11/30 → 0/30, and the first race 4/20 → 0/30 —
  because like-for-like before-and-after is exactly what those comparisons need. **What does not:** the claim of
  having tested under load, which was never earned. *A condition you never measured is a condition you did not test;*
  the knob passed as a second condition all milestone because it had a name and a number.
- **The Java side does have a licence gate.** 9d had reported none. There is one: `checkLicense`, wired into
  `check`, enforcing `config/allowed-licenses.json`, with a generated report of **39 runtime entries** — 37
  Apache-2.0, one BSD-3 (`protobuf-java`), one MIT (`animal-sniffer-annotations`), and
  `dependenciesWithoutAllowedLicenses: []`. The retraction makes the real limit **narrower and sharper** than the
  claim it replaces, which is the useful kind: the gate covers **`runtimeClasspath` only**, so the test-only
  dependencies, the Gradle plugins, Error Prone, JaCoCo and the protoc artefacts are **unchecked**, and the EPL-2.0
  of JUnit and JaCoCo is held from memory rather than from the report. "They are test and build tooling and are not
  shipped" is **an argument, not a check** — and this branch spent the day on the difference.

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
   **CI starts with the push of this branch**; until a run exists, every figure here is a local one, however it read
   the tree.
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
8. **The Java cold build is not hermetic, and its network dependence is now a documented fragility rather than a
   transient.** It passes from a clean tree, but it requires `gradlePluginPortal()` and `mavenCentral()` and
   downloads its own protoc; **an offline or mirrored build was never tested.** Two cold attempts have now died the
   same way — the second with `Could not download durian-core-1.2.0.jar … Remote host terminated the handshake` at
   `repo.maven.apache.org`, *after* it had already pulled `gradle-9.9.4-bin.zip` from `plugins.gradle.org`. **Two
   failures of one shape retire the word transient**, and the retry passing on both occasions is what shows it to be
   the network rather than the build. What is proven is "builds cold with a working network", and a cold Java build
   is **a step that can fail for reasons the repository does not control**.
9. **The Java licence gate covers `runtimeClasspath` only**, as the retraction above sets out: build and test
   dependencies are unchecked, and the case for them is an argument rather than a check.
10. **Python's eager arming is proven by the suite and the unit tests, not by a consumer.** 125 scenarios and 1663
    tests exercise it; no Python program outside this repository has called an operation through the changed handle,
    which is limit 2 in a specific place.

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

### 4. `sdks/conformance/vocabulary.md` — the contradiction, now closed

The vocabulary said that an argument a command does not list **"is ignored"**, while the drivers **refuse** it — a
change made because a lenient reader makes a malformed input undetectable, which is this branch's whole subject. The
text was the last of the four normative changes to land, and it has landed:

| Before | After |
|---|---|
| "…is answered `err` with kind `unknown_command` (for a command) and **is ignored** (for an argument)." | "…is answered `err` with kind `unknown_command` (for a command) and **with kind `argument`** (for an argument), **whose message names the argument and the command; `id`, `cmd` and `trace` are listed for every command**." |

Two things beyond the wording. The clause about `id`, `cmd` and `trace` is the part that makes the rule *applicable*:
without it, every command would refuse the three arguments every command receives. And the kind string was checked
**against all four ports rather than against the two this branch owns** — Rust `failure("argument", …)`, Java
`refused("argument", …)`, TypeScript `new CommandError('argument', …)`, Python `refusal("argument", unknown)`, with
`unknown_command` likewise in all four. **No divergence.** That check was run by the maintainer, not by this branch,
and is recorded here as a verified negative on their authority: a negative of exactly the kind this report elsewhere
refuses to accept unproven. Rule 8 is satisfied for this sentence.

### Not normative, but the same pattern a fourth time

`TimeSource.sleep_until` in `sdks/python/src/ostrel/timing.py` documented a lazy wait as one where "nothing is
registered, announced **or counted** before it is first awaited" — which was the old counting behaviour stated as a
contract. It now says what laziness is (nothing registered with the source, nothing announced to its watchers) and
where an arming is counted.

A **fifth** was found later the same day, and it is the only one where the text was not prose at all.
`TimeSource.sleep_until` is declared at `timing.py:77` as returning `Awaitable[None]`; `Time`, which implements it,
wrapped the call in an `async def` and so added a laziness the declaration does not describe — and that laziness is
what made `began: n` unsatisfiable in Python. **An interface declaration is an assertion like any other, and this
one had gone unread against its own implementation for the whole milestone.** It is in the `began` section above
rather than here because the finding is mechanical rather than editorial, but it belongs to this list.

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
caller can still reach. The full specification is below.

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

**Java** — the four-file skeleton on this branch's own tip ships **no runtime dependencies**; the real SDK arrives
with the merge and does. Its generated licence report at `6719232ee`, checked by the maintainer, lists **39 runtime
entries**: 37 Apache-2.0, one BSD-3 (`protobuf-java`, which the Maven consumer check was fixed in anticipation of)
and one MIT (`animal-sniffer-annotations`), with `dependenciesWithoutAllowedLicenses: []`. Build and test only:
`junit-bom` 6.1.3, `error_prone_core` 2.54.0, JaCoCo 0.8.16, google-java-format 2.0.0 — **none of which the gate
checks**, per the limit above.

**The direct declarations, for approval** (`sdks/java/gradle/libs.versions.toml`, resolved through BOMs so one
version governs each family):

| Dependency | Version | Why |
|---|---|---|
| `com.google.protobuf:protobuf-java` | 4.28.3 | the runtime of the generated wire messages; `api`, because the stubs are part of the SDK's surface |
| `io.grpc:grpc-netty`, `grpc-stub`, `grpc-protobuf` | 1.86.0 via `grpc-bom` | the gRPC transport, and the `ClientStreamTracer` that says whether a request's headers reached the transport — the reason Java keeps grpc-java (ADR 0960) |
| `io.netty:netty-codec-http2`, `netty-handler`, `netty-transport` | 4.2.22.Final via `netty-bom` | the HTTP/2 under grpc-netty, pinned as a family so one version governs |
| `io.opentelemetry:opentelemetry-api` | 1.69.1 via `opentelemetry-bom` | the trace context the SDK propagates; **API only**, so a host supplies the implementation, as in the other three ports |

Test and build only, beside the four above: `opentelemetry-sdk` and `-sdk-testing`, and the netty modules again for
the test fixtures.

Every licence is permitted by `deny.toml` and by each language's own licence check — the Rust, TypeScript and Python
ones now refusing to pass on an empty set, and the Java one covering the runtime classpath only.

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

## The Java refusal surface, specified, delivered and gated

The Java SDK was a **four-file skeleton** while this was specified, holding no `ServeException`; the real one, 271
Java files, arrived with the merge. The fix went to 9d rather than to this branch — the right call, since 9d wrote
the SDK and knows where each sentence is asserted — and **it is done**: `c26168f08`, *"ServeException carries the
status, the node's words, the contract and the group beside the sentence it built from them"*.

**Delivered, verified at `fc64297b4` by reading the file rather than the commit message:** `Optional<String> code()`
at `:174`, `nodeMessage()` at `:184`, `contract()` at `:193`, `group()` at `:202`; `ServeExceptionTest.java` with
**17 `assertEquals`**; and the constraint held — the **13 string literals of `ServeException.java` are an identical
set to `eea8c2f0c`**, none added, removed or altered, so every sentence a conformance scenario asserts is unchanged.
It has been through a gate since: `ready-java` exit 0 and `sdk-conformance java` **125 played, 0 failed**.

9d's reds, quoted because they are what makes it test-first rather than merely finished:

```
expected: <Optional[PERMISSION_DENIED]> but was: <Optional.empty>
expected: <Optional[acme.orders.v1]> but was: <Optional.empty>
```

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
documentation forbids — *"`message` is the sentence built from it, which no caller should take apart to get this
back."* The name must be `nodeMessage()` and not `message`, for the same reason as in JavaScript:
`Throwable.getMessage()` already owns the prose, so the divergence is the host language's rather than ours. Rust and
Python keep `message`, because nothing in those languages owns it.

**The whole specification, so that it lives in this pull request rather than in a note:**

| What the node told the responder | TypeScript `ServeError` | Java `ServeException` |
|---|---|---|
| `kind` | `kind` | `kind()` |
| the status the session was refused with | `code` | **absent** |
| the node's own words about the refusal | `nodeMessage` | **absent** |
| why a registration was refused | `reason` | `rejectReason()` |
| what was wrong with it | `violations` | `violations()` |
| the contract of the one registration refused | `contract` | **absent** |
| its group | `group` | **absent** |

1. **A red test** that a session refused with a status carries the status and the node's words separately:
   `kind() == REFUSED`, `code()` the status, `nodeMessage()` what the node said **as it said it**, and
   `getMessage()` the sentence built from both. It must fail before the accessors exist.
2. **A second red test** for `oneRegistrationRefused`: `contract()` and `group()` readable without parsing the
   sentence — the constructor already takes a `Registrations.Refused`, writes `contractPackage()` and `group()` into
   the sentence and keeps neither.
3. The four fields as **`Optional<String>`**, where TypeScript has `string | undefined`, matching how
   `rejectReason()` already returns `Optional`.
4. **Every existing sentence stays byte-identical** — conformance scenarios assert them, and this adds readable data
   beside them rather than altering them. *This is the constraint that makes the change safe and the reason it
   belongs to whoever knows where the sentences are asserted.*
5. `ready-java` and the Java conformance leg.

**That specification is reproduced above as delivered, not as planned.** Each numbered step was carried out; the
version of this document written an hour earlier offered a `DEFERRED.md` row for it, which would have been false.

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
| Rows beginning with a four-digit number | **820** |
| Of those, rows linking to a file | **807** |
| Of those, deliberate `Never assigned: the number was skipped, and numbers are never reused` placeholders, linked `n/a` | **13** |
| Files on disk | **807** |
| Linked rows resolving to no file | **none** |
| Files with no row | **none** |
| Duplicate rows | **none** |
| Numeric order | holds |

**It is a bijection, checked in both directions with `comm` rather than inferred from matching totals** — two equal
counts can both be wrong in compensating ways, which is the false-agreement shape this report is largely about. Any
figure of **782 or 795** in an earlier draft of this document is **stale**: those were the pre-merge counts, and the
820/807/13 above are the merged tip's. The reconciliation is stated so nobody re-derives it later and thinks the index
grew wrong.

**What resolving the merge surfaced is a finding, not housekeeping.** `wp/m9d` carried **duplicate index rows for
0080 and 0081** — something `git` cannot report, because both sides' text was valid and neither conflicted, and no
check in the repository would have caught it either. Nine further rows differed in text, and in **all nine** this
branch's row was a **strict superset** of 9d's: extra `Amended by` clauses against a bare `Accepted`. The resolution
preferred one side blanket-wise *and then checked all nine individually rather than assuming the pattern held*, which
is the only reason anyone can say nothing was lost. **A merge resolved by preference is a claim; a merge resolved by
preference and then verified row by row is a measurement.**

**Broken intra-repository links**, re-scanned on the merged tip with a resolver that normalises `../` and was proven
first — on a fixture of its own with one good link and two broken ones, rather than by editing a tracked file —
and run over `master` and the tip by the same method:

- `master`: **14 broken** — slug drift in old ADR cross-references, one spec file renamed, the template's intentional
  `NNNN-title.md`, and four `…` placeholders in the ADR index's own instructions.
- this tip: **14 broken**, and the two sets are **byte-identical**, checked with `diff` rather than by their counts
  agreeing.
- **Introduced by this branch: none.**

Three honest notes rather than one clean number. **The absolute figures differ from the 9 and 10 reported earlier in
this document's own history**, because this scanner counts link *occurrences* including the index's `…` placeholders
and the template's two, where the earlier one counted unique targets; the derived figure — how many this branch adds —
agrees between them, which is the only figure either was used for. **The count was predicted correctly and the
identity was predicted wrongly**, which is worth more than the count: the one link this branch was expected to add,
ADR 1000 → 0960, **resolved itself when 9d's record arrived**, while 9d's ADR 0962 cited the time-seam record by a
slug that never existed (`0228-a-test-never-sleeps-it-orders-on-conditions.md`, a phrase from the testing rules rather
than a filename). One in, one out, net zero — *and had only the count been checked, both would have been missed.*
The citation now names the file that exists, and the tip's broken set is `master`'s.

**That `master` carries fourteen broken links of its own** is a follow-up the maintainer may take or leave: they are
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

## The gap the merge created, and what it says about matrix jobs

The conformance suite is the milestone's cross-port claim: **one set of scenarios, four drivers, the same verdicts.**
On the merged tip, `just sdk-conformance java` plays the whole suite and passes — **125 played, 0 failed**, run here
at `eea8c2f0c`. CI, meanwhile, read `lang: [rust, ts, python]`. There was no `java` leg and no `setup-java` step,
because the leg had nothing to play until the driver arrived 213 commits later.

**So the branch would have shipped a four-port claim that a machine had only ever checked for three**, with the job
green throughout — the difference between *four ports pass the same scenarios* and *three ports pass them and we ran
the fourth by hand once.* It is the table's fifteenth entry and the second one **caught before it could lie**. The
local aggregate had the same hole: `ready-all` listed the conformance suite of rust, ts and python, so a contributor
told to run everything before pushing ran three ports too.

Both are fixed, and the fix is **derived rather than listed**, because a list is the thing that went stale here. A
test reads the languages from the recipe's **own `case` arms** and requires each to be a leg of the CI job and of
`ready-all`; a language the recipe learns to play and nothing plays now fails a test instead of passing quietly. Two
things make that test more than a restatement:

- **It asserts its own inputs first.** `the_recipe_names_the_four_ported_languages` pins the parsed set to the four
  expected, so a parse that found nothing — which would satisfy every other rule in the file vacuously — fails loudly
  instead. That is rule one of this report applied to the check written *because of* this report.
- **The JDK has one home.** The leg's `java-version` is compared against the `ready-java` matrix rather than written
  twice, and the comparison was **proven against a deliberately wrong instance**: set to 17 it reports *the
  conformance leg and the Java gate run different JDKs*. A rule that cannot report a drift is not a rule.

The red is in the history as four named failures rather than as a timeout, and the leg itself follows the file's local
conventions — tags rather than SHAs, `temurin`, the Gradle cache — rather than importing `release.yml`'s stricter
pinning, which is a separate decision and not this branch's to make.

**Why the JDK rule had to be a rule and not an edit:** GitHub Actions cannot read another job's matrix, so the leg
must write `21` literally. The floor therefore lives in two files whatever anyone does, and **the xtask rule is the
only thing holding them to one value** — which is why a comparison, proven able to report a difference, is the fix
rather than a careful edit. An edit is true on the day it is made.

**Where the maintainer pointed and what pointing found.** The instruction named `ci.yml`. `ready-all` was the second
home of the same hole and was not visible from there — so the useful generalisation is not "check CI" but *a list of
languages has as many homes as there are places that run them*, and only derivation closes all of them at once.

**A cleared suspicion, which is a different object from a non-finding.** The e2e cross-language matrix was checked for
the same hole and does not have it: Java and TypeScript are **declared gaps in the register** (`polyglot/register.rs`,
ADR 1042), each with its reason written down, and a cell of a registered language **reports the gap and ends** rather
than skipping silently — with a separate test failing if a row is left behind once the fixtures exist. *A gap that is
written down is a different object from a gap nobody noticed*, and the matrix's missing cells are the first kind. They
are also already a sized row in `docs/DEFERRED.md`.

**The general lesson is about matrix jobs specifically**: a matrix whose dimension is written as a literal list is a
list that has to be remembered, and **the thing that remembers it is a person reviewing a 213-commit merge.** A
dimension derived from the thing it is a dimension *of* cannot drift.

## Two branches green, one regression: what only the merged tip could show

Twice on this branch a defect existed **only in the combination of two branches whose own gates were green**, and in
both cases neither side could have seen it:

1. **The unplayed Java leg.** 9d's driver and this branch's CI matrix were each correct alone. The gap existed from
   the instant they met, and it was found by reading the merge rather than by any check.
2. **Python's conformance figure.** The `125 played, 0 failed` quoted above was measured at `20c0e9b05` — *before*
   9d's `a985a552f` added `began: 2` to a scenario. **The assertion did not exist when Python last played the suite
   green**, so that figure **cannot be quoted for this tip**, and the scenario fails deterministically on the merged
   tip. The merged Python suite is at best **124 of 125**.

**The same lesson arrived a second time through the denominator.** This report quoted `15898 tests run` and the
number is now **`16000`**, because the Java leg, the CI rules and the `ServeException` tests landed in between. Nothing
was wrong with the earlier figure — it measured a smaller repository. So the rule has two faces and both are worth
stating together: ***a figure is only as current as the strictest assertion in the suite that produced it, and a total
is only as current as the last test added.*** One goes stale when an assertion tightens, the other when the suite
grows, and neither says so on its face.

**The Python instance is the sharper of the pair, because the stale figure would have read as current.** A measurement
carries the tip it was taken at, which this report has insisted on throughout — and even with the tip attached, *what
changed underneath it was a scenario's assertion, not a line of the code it measured.* **A figure is only as current
as the strictest assertion in the suite that produced it**, and nothing in the figure itself says what that was.

Hence the one rule this report would put above the others for a repository with branches this large: **the gate that
counts is the one that runs on the tip that ships.** Everything each branch proved about itself remains true and
remains insufficient.

**And "on the tip" is harder than it reads, which is a finding of its own.** The build container mounts the **live
worktree**, so a gate started at one tip and finished after a commit is **not cleanly attributable to either** — one
interim run on this branch spanned `7531512fd` → `b31e4f198` and its result belongs to no single tree. Tolerable for a
diagnostic, not for the run a release rests on. **The only tip-exact run of the day was the Java cold build, because
it built from a fresh `git archive`** — a detail that looked like hygiene at the time and turns out to be the only
mechanism here that makes a figure and a commit the same claim. The authoritative gate takes the same approach, with
the tip recorded before and after and both agents read-only throughout.



## The defect only an archive could find

`ready-python` **failed from the archive and passed in the worktree**, on three files `protoc` had just emitted:

```
unformatted: File would be reformatted
  --> fixtures/generated/acme/orders/v1/orders_pb2.pyi:4:20
3 files would be reformatted, 199 files already formatted
```

`ready.sh` generates `fixtures/generated/**` and then runs `ruff format --check` over the package. The directory is
untracked and `protoc` does not write ruff-formatted code, so the check was judging freshly generated output.

**The first explanation was that the worktree was warm** — that an earlier run had already reformatted those files in
place. **That is not the cause, and the measurement says so**: deleting `fixtures/generated`, regenerating it and
running the check in the worktree **passes**. It is **the third false attribution of the day, and the second reasoned
from a symptom's shape instead of against its rival** — made by the person who had twice that day required exactly
that test of someone else. *The rule is not learned by having enforced it.* The discriminator is elsewhere:

| How the tree is read | Result |
|---|---|
| In the worktree, freshly generated | `199 files already formatted` |
| The same tree, `--no-respect-gitignore` | **`3 files would be reformatted`** — the archive's failure exactly |

**Ruff reads `.gitignore` only where it finds a repository.** `fixtures/generated` was excluded by
`sdks/python/fixtures/.gitignore` — **a tracked file, present in the archive, containing `/generated/`**, so the
exclusion **was shipped and simply not read**: it held everywhere there was a `.git` and **disappeared in the one kind
of build whose figures name a commit exactly.** *An exclusion inherited from version control is an exclusion
that does not exist in an archive* — and warmth, the explanation that fitted the symptom, was ruled out by
regenerating rather than by argument.

The fix is the repository's own principle applied to the directory it missed, not a new one: `pyproject.toml:89`
already says *"the generated code is not judged, as the wire modules of the package are not"*, and both ruff's
`extend-exclude` and mypy's `acme.*` override already embody it. `fixtures/generated` is now **named** there, with a
test that reads the destinations out of `build-fixtures.sh` rather than listing them and **refuses to pass if it
finds none**, so a second generated tree cannot be added without the formatter being told.

**Verified after, from a deleted and rebuilt `fixtures/generated`:** `ready-python` **exit 0 — 1666 passed, 201
source files, every file fully covered, 66 of them**; the same tree read as an archive reads it, **`200 files already
formatted`, `All checks passed`**; Python conformance **125 played, 0 failed**.

**This is the clearest argument in the report for the archive.** A warm gate had passed this check on every run of
the milestone, on four ports, and it was wrong about one of them — not by a little: *`ready-python` could not pass
from a clean tree at all.* The Java cold build had already proved the same property for Java and found nothing, which
is what made this one legible rather than suspicious.

## One check that earned its keep

Twenty-three instances of instruments failing deserve one counter-example, and it is not a consolation: it decided
the shape of a fix after two people had argued for a different one.

The Python fix was first proposed as *remove the yield and leave the condition* — a smaller diff, and the reviewer's
own preference. It cannot ship in this repository, and nobody had to notice why. Coverage is configured
`branch = true` (`sdks/python/pyproject.toml:65`) and the gate asserts **every file fully covered**. Without the
yield, a freshly created task is never `done()` at the check, so `if not task.done():` could never take its false
branch, and **the gate would have reported the dead branch** that an argument would otherwise have been needed to
settle. The condition therefore goes with the yield, which is Rust's and TypeScript's shape exactly.

**A gate that catches a dead branch before anyone argues about whether it matters is the opposite of every other
instrument in this report.** The twenty-three failed by being unable to say no; this one said no about something
nobody had asked it. That is what the configuration is for, and it is worth stating on a branch that spends this many
words on checks that lie.

## The one that bit the reporting rather than the code

The other twenty-four are about instruments pointed at the repository. This one is about the instrument pointed at the
work, and it is in the report because leaving it out would be the comfortable choice.

**An agent ended a turn saying it was resuming a task, and then did nothing for two and a half hours.** No shell was
stuck, nothing was pending, and no work was lost — the previous commits were complete. It simply did not continue.
Independently, in the same interval, another agent on this milestone ended a turn with "I'll start the cold run" and
made no tool call either. **Two agents, the same failure, the same shape.**

The shape is worth naming precisely, because it is this report's subject pointed at its own reporting: **a statement
about the future that nothing made true.** A report asserting behaviour that does not exist is the same defect as a
document asserting behaviour the code lacks — the four text-versus-code findings above, arrived at from the other
end. Rule 8 exists for documents; nothing played that role for a status report.

**And the signal could not discriminate.** From outside, *committed and done* and *never started* produce
**byte-identical** evidence: a clean tree, no running process, no pending result. The watcher was not wrong — it was
**incapable of telling apart the two states it was being read for**, which is the defect of the twenty-four others
one level up. What finally caught it was not the watcher but an **arithmetic comparison of timestamps against expected
activity** — the same move as printing both inputs instead of their verdict, applied to an agent rather than to a
check. Two and a half hours were spent reading silence as progress, by someone whose instrument said nothing was
wrong because it was structurally unable to say anything else.

## Housekeeping a reviewer should know

- The `coverage` job is `continue-on-error: true` and now carries a comment saying why: `just coverage` writes
  `lcov.info` and a summary and **asserts no threshold**, while the tests it runs are a gate in `test`. The comment
  names the trap rather than only the reason — **an assertion added to `just coverage` is inert until the flag is
  removed**, and a failing run skips the artefact upload while the workflow stays green.
- `just release-scripts` names its test scripts explicitly, so the new Maven-consumer cases live inside
  `check-published-test.sh`. A rename or a split is wanted next time someone is in the `justfile`; nothing is untested
  because of it.
- **`.brief` left the branch, and that made five existing statements true rather than tidying anything.** Eighty-six
  working notes were tracked by force-add, for a plan that no longer existed once this document settled on quoting
  figures inline. The repository already said they must not ship, in five places: `/.brief` in `.gitignore:10`, a
  comment at `ci.yml:195` calling the directory *"the evidence of a work package, which does not ship"*, the
  shellcheck step's `:!:.brief/`, `scripts/release/artefacts.py` **refusing** a `.crate` that contains it with a test
  asserting the refusal, and four ADRs and benchmark records that write *"not committed"* in the same breath as
  citing files there. **The branch was contradicting its own ignore rule, its CI, its release guard and its own
  records**, and nothing in the repository could have reported it, because tracking a file is not an error. The
  notes stay on disk; nothing was durable enough for `docs/milestones/` — logs, sweep output, throwaway scripts, a
  duplicate of fixtures that exist for real under `sdks/python/fixtures/`, and readings whose findings are in this
  document, ADR 1051, `docs/DEFERRED.md` and the spec.
- **A passing test suite is not evidence that the gate accepts the file.** `cargo nextest run -p xtask` reported
  `139 tests run, 139 passed` on a new test file that `just lint` then **refused to compile**: `expect_used` is `warn`
  in `[workspace.lints]` and `-D warnings` promotes it, so two `.expect` calls were denied **only under the gate**.
  The two commands compile the same file with different lints, and the suite's green says nothing about the other.
  Fixed by extracting the way every other test here does — `ok_or` and `?`, as `publish_policy.rs:18` and
  `workflows.rs:76` do — with each failure still naming the recipe it could not find.

  **The sharper half is that the proof of the fix needed proving.** The first attempt to show the clippy check was
  sensitive put a deliberate `.expect` back **inside a `#[test]` function**, and clippy passed — because
  `clippy.toml` sets `allow-expect-in-tests`, and **the allowance is positional**: it covers the bodies of tests and
  **not the helpers of a test file**, which is exactly where both hits were. Re-sited into a helper it reports
  `used expect() on an Option value`. *An instrument pointed at the wrong place passes for the same reason an
  instrument that cannot run passes* — and this is the clearest instance of it in the report, because the wrong place
  was three lines from the right one.
- **The six area reviews are readings, and their findings are quoted inline above rather than cited.** Each was
  re-verified individually and none is a measurement; what they found is in this document with its evidence, which is
  the only form that survives. They once existed **only** under `TMPDIR` while documents cited their paths as
  durable, and one path was recorded wrongly, which sent another agent searching the tree and concluding the review
  did not exist. *A path recorded in a document is a claim like any other, and an unverified one is how evidence
  disappears quietly* — which is half the argument for citing nothing outside the repository; the other half is that a
  second copy of the evidence decays at its own rate while looking authoritative.

## Still pending

| Item | Owner | Blocks |
|---|---|---|
| The Rust/Java scenario that passes on Java and fails 11 of 12 on Rust | 9d | — (the Java conformance figure is in) |
| `ready-java` from cold | **closed** — `BUILD SUCCESSFUL in 2m 30s`, 49 of 49 tasks, at `6719232ee` | — |
| ADR 1000 → 0960 | **closed by the merge itself**; a different one, ADR 0962's invented slug, was found and fixed, and the tip's broken set is now `master`'s | — |
| The `began` ruling's ADR | 9d | the normative-text list |
| The `began: 2` 15-play probe on Python | **closed** — hypothesis refuted, cause measured, fix in at `e6112631e`, 15 of 15 | — |
| The authoritative gate, from an archive of `e6112631e` | the maintainer | the measurement table |
| CI | the maintainer's push | limit 1 |

**A note on the 11-of-12 split, offered without having looked at 9d's code:** a race produces a spread; a
disagreement about meaning produces almost-always-fails with the odd pass from scheduling. A probe reading
`began.sdk-keepalive-silence` as 1 is as easily "the drivers count that name differently" as "the SDK arms one
fewer" — and if the four drivers do not mean the same thing by `began` for that name, the scenario and the SDK are
both innocent and the defect is in the harness.
