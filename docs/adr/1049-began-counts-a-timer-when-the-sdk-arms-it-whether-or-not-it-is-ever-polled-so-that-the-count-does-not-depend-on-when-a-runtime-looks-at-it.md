# 1049. `began` counts a timer when the SDK arms it, whether or not it is ever polled, so that the count does not depend on when a runtime looks at it

- Status: Accepted
- Date: 2026-12-20

## Context

`began: n` of `asleep` ([1045](1045-asleep-can-wait-for-the-total-of-timers-that-began-so-that-a-scenario-names-the-timer-it-means-and-a-stale-or-still-asleep-one-cannot-answer-for-it.md)) completes once `n` timers of a name have begun in all, "whether they are asleep, ended or dropped". The four drivers counted a timer into `began` at three different instants. Java and TypeScript count it when it is created. The Rust driver counted it at its first poll, and the Python driver at its first await.

The scenario `a_stream_that_is_silent_for_three_intervals_before_accepted_ends_the_keyed_call_and_is_not_sent_again` waits with `began: 2`. Measured on one Rust binary with only the scenario file changed, it failed 0 of 20 before `began: 2` (md5 `8c9d869ea8d1`) and 19 of 20 after (md5 `22e6646ab873`). The Rust SDK creates the second silence timer every time, and polls it in one play of eight, because its read is biased toward a frame that is already there. The count read 1 in 14 plays and 2 in one: a count that depends on the executor cannot be asserted on. Python reads 1 and its `began: 2` never completes. The cause there is a different one, below.

`PROTOCOL.md` did not say which instant counts. Its sentences define when a timer is asleep, and that a timer that is due at its first poll begins and ends without being asleep. The `began` row already read as every armed timer counting. This decision makes that explicit; two drivers were inconsistent with it.

## Decision

A timer has begun when the SDK arms it, whether or not anything ever polls, awaits or completes it. A timer that is armed and dropped without a poll has begun; a timer polled many times has begun once. `PROTOCOL.md` says so, and the Rust driver counts in `sleep_until`.

The count that `asleep` reads for its second clause, what began since the last `advance` with none asleep, stays at the first poll in the Rust driver. Counted at creation, an armed and not yet polled timer would answer an `asleep` step before it is asleep, and the `advance` after it would miss the timer; `settled_completes_once_enough_waits_are_asleep` failed on exactly that. In Java and TypeScript a timer is asleep or ended the moment it is created, so the two instants coincide there.

## Consequences

- `began` is assertable and does not depend on scheduling. It no longer shows that a timer was used: an armed and immediately dropped timer counts. This is the other side of the trade of [1045](1045-asleep-can-wait-for-the-total-of-timers-that-began-so-that-a-scenario-names-the-timer-it-means-and-a-stale-or-still-asleep-one-cannot-answer-for-it.md). Whether a timer was used is read from `asleep` and `ended`.
- The test `a_wait_is_not_registered_before_it_is_first_polled` is retired. It encoded the contract this decision supersedes, that a timer never polled has not begun. The contract changes by this decision and not because the test was in the way. It is replaced by `a_wait_has_begun_when_it_is_armed_and_is_not_asleep_before_it_is_first_polled` and `a_wait_that_is_armed_and_dropped_without_ever_being_polled_still_counts_as_begun`, which failed before the change by a count of 0 against 1, and by the guard `a_wait_is_counted_once_however_often_it_is_polled`, which passes before and after.
- The definition is pinned per driver, by a clock test that reads `began` before any poll. It is not pinned mechanically: the test that reads the argument table against the documents cannot read an instant from prose.
- Four ports agreed on a word and disagreed on its meaning, for two different causes: the Rust driver counted at the first poll, and Python's SDK arms a coroutine that its clock cannot see until the loop steps it. 125 green scenarios noticed neither.

## What is established about Python (assembly, verbatim)

**The conditional warning was right and the condition held.** Assembly moved Python's `began` to
count at the arming (`_Timer.__init__`), and moved the since-advance counter with it. That made
`asleep`'s second clause — enough begun since the last advance and none asleep — answerable by a
timer that was armed and not yet asleep, so the `advance` that followed would have missed it: the
same defect, by the same mechanism, as Rust's. It is fixed by the same split, with the same names:
`began` at the arming, `polled_since_advance` at the first poll.

**Two things qualify it.** First, **the state was unreachable through the seam the SDK uses**: no
`await` falls between `_Timer.__init__` and the registration into `_asleep`, so construction and
registration happen in one synchronous step and nothing can observe the gap — verified by reading
every `await` in the class and by a probe in which `settled` answered with the timer already asleep
and the following `advance` did not miss it. Python was therefore broken **in definition** and not
in behaviour, and was fixed for the definition: `PROTOCOL.md` and this ADR now define the two counts
differently, and a port agreeing by accident while contradicting the document is the divergence
worth closing. Second, **no Python test covered that clause at all** — Rust's
`settled_completes_once_enough_waits_are_asleep` caught the break immediately, where 1659 Python
tests and 125 scenarios were green with the defect in place.

**Python's original divergence now has a named cause, and it is not Rust's.** `Time.sleep_until` is
an `async def`, so what the SDK arms is a **coroutine**; `ManualClock.sleep_until` — the only place
the driver can count anything — does not run until the loop first steps that task. Measured:

    began before the loop steps the task: 0
    began after the task is cancelled:    0
    began after one step:                 1

So a timer the SDK arms and the select never reaches is counted **nowhere**, under either
definition, and **counting at `_Timer` construction cannot fix it**, because that construction is
itself inside the un-stepped coroutine. This is the shape of `Session.arm_timers`
(`responder/session.py:637`), which does `ensure_future(time.sleep_until(...))` for timers the loop
may never step.

**What would fix it is in the SDK, not the driver:** `Time.sleep_until` returning the source's
awaitable eagerly — a plain `def` returning `Awaitable[None]`, which is exactly what the
`TimeSource` protocol already declares at `timing.py:77`. `Time` adds a layer of laziness the
protocol does not require. **Assembly had not made that change when this was written**: it alters
when a timer becomes asleep and is therefore cross-port semantics, which is 9d's to rule on. It has
since been made, at `20c0e9b05` on `wp/m9`: `Time.sleep` and `Time.sleep_until` are plain `def`s, all
125 scenarios play with none touched, and `ready-python` passes at 1663 tests.

**What remains unestablished, stated as such.** That this mechanism is what makes `began: 2` fail
15 of 15 on Python is a **strong inference from the code and the numbers above, not a measurement**:
9d's `began: 2` scenario and the `begun` command row are not on assembly's tip, so the 15-play probe
still cannot be run there. The hypothesis wording in 1049 should not be softened on the strength of
this paragraph — what is established is the mechanism, not its responsibility for that symptom.

## Ruling: arming is eager in the Python SDK

`Time.sleep_until` becomes a plain `def` that returns the source's awaitable, which is what the `TimeSource` protocol already declares. I had no semantic objection, and the reason does not depend on who ruled: the Rust `sleep_until` is already a plain function that counts when it is called, and Java and TypeScript do the same, so this makes Python's `Time` match the other three and the protocol it declares. Without it the `PROTOCOL.md` definition, that a timer has begun "whether they are asleep, ended or dropped", is one a port cannot honour. Assembly builds it test-first and replays all 125; a failing scenario is a finding to report and not a number to fix.
