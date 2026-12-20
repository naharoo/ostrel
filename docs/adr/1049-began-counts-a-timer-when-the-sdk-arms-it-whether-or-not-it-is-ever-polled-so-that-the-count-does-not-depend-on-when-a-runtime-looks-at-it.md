# 1049. `began` counts a timer when the SDK arms it, whether or not it is ever polled, so that the count does not depend on when a runtime looks at it

- Status: Accepted
- Date: 2026-12-20

## Context

`began: n` of `asleep` ([1045](1045-asleep-can-wait-for-the-total-of-timers-that-began-so-that-a-scenario-names-the-timer-it-means-and-a-stale-or-still-asleep-one-cannot-answer-for-it.md)) completes once `n` timers of a name have begun in all, "whether they are asleep, ended or dropped". The four drivers counted a timer into `began` at three different instants. Java and TypeScript count it when it is created. The Rust driver counted it at its first poll, and the Python driver at its first await.

The scenario `a_stream_that_is_silent_for_three_intervals_before_accepted_ends_the_keyed_call_and_is_not_sent_again` waits with `began: 2`. Measured on one Rust binary with only the scenario file changed, it failed 0 of 20 before `began: 2` (md5 `8c9d869ea8d1`) and 19 of 20 after (md5 `22e6646ab873`). The Rust SDK creates the second silence timer every time, and polls it in one play of eight, because its read is biased toward a frame that is already there. The count read 1 in 14 plays and 2 in one: a count that depends on the executor cannot be asserted on. Python reads 1 and its `began: 2` never completes; whether that has the same cause is not established here.

`PROTOCOL.md` did not say which instant counts. Its sentences define when a timer is asleep, and that a timer that is due at its first poll begins and ends without being asleep. The `began` row already read as every armed timer counting. This decision makes that explicit; two drivers were inconsistent with it.

## Decision

A timer has begun when the SDK arms it, whether or not anything ever polls, awaits or completes it. A timer that is armed and dropped without a poll has begun; a timer polled many times has begun once. `PROTOCOL.md` says so, and the Rust driver counts in `sleep_until`.

The count that `asleep` reads for its second clause, what began since the last `advance` with none asleep, stays at the first poll in the Rust driver. Counted at creation, an armed and not yet polled timer would answer an `asleep` step before it is asleep, and the `advance` after it would miss the timer; `settled_completes_once_enough_waits_are_asleep` failed on exactly that. In Java and TypeScript a timer is asleep or ended the moment it is created, so the two instants coincide there.

## Consequences

- `began` is assertable and does not depend on scheduling. It no longer shows that a timer was used: an armed and immediately dropped timer counts. This is the other side of the trade of [1045](1045-asleep-can-wait-for-the-total-of-timers-that-began-so-that-a-scenario-names-the-timer-it-means-and-a-stale-or-still-asleep-one-cannot-answer-for-it.md). Whether a timer was used is read from `asleep` and `ended`.
- The test `a_wait_is_not_registered_before_it_is_first_polled` is retired. It encoded the contract this decision supersedes, that a timer never polled has not begun. The contract changes by this decision and not because the test was in the way. It is replaced by `a_wait_has_begun_when_it_is_armed_and_is_not_asleep_before_it_is_first_polled` and `a_wait_that_is_armed_and_dropped_without_ever_being_polled_still_counts_as_begun`, which failed before the change by a count of 0 against 1, and by the guard `a_wait_is_counted_once_however_often_it_is_polled`, which passes before and after.
- The definition is pinned per driver, by a clock test that reads `began` before any poll. It is not pinned mechanically: the test that reads the argument table against the documents cannot read an instant from prose.
- The Python driver counts in `_run`; the TypeScript and Python drivers are the assembly's files. The change for Python is to count in `ManualClock.sleep_until` when the timer is constructed. It is relayed, not made here, and whether it fixes `began: 2` is for Python's own run to show.
