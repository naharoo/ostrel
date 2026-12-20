# 1051. The Python time handle asks for a wait before it reads the answer, because `began` counts a timer at the ask

- Status: Accepted
- Date: 2026-12-20

## Context

`Time.timeout(wait, limit, within)` races an answer against a wait. Python's version yielded once with `await asyncio.sleep(0)` and asked its source for the wait only `if not task.done()`, documenting that "the wait is not started for an answer that needs no waiting".

[1049](1049-began-counts-a-timer-when-the-sdk-arms-it-whether-or-not-it-is-ever-polled-so-that-the-count-does-not-depend-on-when-a-runtime-looks-at-it.md) rules that `began` counts a timer **at the ask**. Under that rule a port that declines to ask is not merely faster — it is **observably different**, and legitimately lower. The two statements cannot both stand.

The conformance scenario `a_stream_that_is_silent_for_three_intervals_before_accepted_ends_the_keyed_call_and_is_not_sent_again` reads `began: 2` for `sdk-keepalive-silence`, naming the timer armed after the keepalive rather than the one still asleep. On Python it failed **15 plays of 15**, at `completes z_silent`, after the eager-arming change of this milestone had already made an arming visible to the clock at all. A probe read `began` as **1** on Python against **2** on Rust at the instant one timer was asleep.

The condition is not what separates the ports. Java's `Time.within` is conditional too, and TypeScript's `timeout` and Rust's are not, so the ports split two and two. **Java checks `isDone()` synchronously, when a frame from the network has had no opportunity to arrive; Python yielded first, and a keepalive already buffered completes in exactly that step.** Python asked less because it looked later, not because it asked conditionally — so Java satisfies the assertion through *when* it checks, which holds only while no frame is ever buffered at that instant.

## Decision

`Time.timeout` asks its source for the wait **before** it reads the answer, unconditionally, which is the shape Rust and TypeScript already have.

The sentence retracted from the docstring is "the wait is not started for an answer that needs no waiting". The other half of the old docstring is kept and is **not** implemented by the yield: `timeout` reads `answered = task.done()` **after** the race, so an answer present when the race ends wins even where the wait ended beside it. Java reaches the same resolution by re-checking `isDone()` twice and Rust by `biased`. A test of a wait of no time at all — which begins and ends within the step it is asked for — against an answer that needs one step pins that guarantee where it lives.

The condition is removed with the yield rather than left to go vacuous. Without the yield a freshly created task is never `done()` at the check, so the branch could never be taken, and `branch = true` coverage would report it unexercised: the gate does not allow a dead branch to stand as a comment.

## Consequences

- Python asks for a wait on every read, including reads a buffered frame answers, so `began` names the same timers on all four ports.
- A wait asked for and immediately dropped is counted, which is 1049's consequence and not a new one: `began` says a timer was armed, never that it was used.
- One timer object is created per already-answerable read where none was created before. The cost is an allocation and a cancellation; the answer still wins the race.
- **Java's pass on that scenario is timing-dependent and is recorded in `docs/DEFERRED.md` rather than changed.** It passes, and its observable behaviour matches Rust's today; changing a green port on an argument rather than on a red is the trade this milestone refused elsewhere. The row says what would break it.
- The conflict was found by measuring a hypothesis that turned out to be false. The eager-arming change earlier in this milestone was necessary for `began` to be visible at all and did not make this scenario pass; the cause reported first — that the read loop did not re-arm — was contradicted by the code, which is one `while True:` in all three ported loops.
