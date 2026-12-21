# 1045. `asleep` can wait for the total of timers that began, so that a scenario names the timer it means and a stale or still-asleep one cannot answer for it

- Status: Accepted
- Date: 2026-12-20

## Context

`asleep` with `count` completes once `count` timers of the name are asleep, or once `count` began since the last `advance` and none is asleep. After a scenario has sent a frame to an SDK that reads lazily, two timers that are not the one it means can satisfy that: the timer the SDK armed before it read the frame, which is still asleep until the SDK reads it, and a timer the SDK armed and dropped since the last `advance`, which counts as begun and is no longer asleep.

Both were seen in the Java SDK, and neither is a defect of an SDK. In `three_missed_keepalives_break_the_stream_and_the_call_is_re_attached` the dropped timer answers `asleep` before the command `result` has armed the timer the scenario goes on to advance: 4 failures in 20 plays of it alone. In `a_stream_that_is_silent_for_three_intervals_before_accepted_ends_the_keyed_call_and_is_not_sent_again` the old timer answers it before the keepalive has been read: 11 failures in 30 plays. A port that arms its next timer a little faster passes both by speed, which a clean run does not show.

A zero `advance` before the `asleep` clears the count since the last advance, so it removes the first mechanism and not the second: with it the second scenario still failed 8 of 30 plays (predicted, before the run, at 5 to 15). It also costs assertion strength: after it, `asleep` can no longer be satisfied by any earlier timer, including one an SDK leaked by mistake, so it hides what a step that checks for a leaked wait exists to find.

## Decision

`asleep` takes `began` as an alternative to `count`: it completes once `n` timers named `wait` have begun in all, whether they are asleep, ended or dropped. `began` is a positive whole number; `count` and `began` together, and a `began` that is not a positive whole number, are refused with the error kind `argument`. The total only grows, so no timer armed and dropped earlier can stand in for one armed later, and no timer still asleep can either.

`a_stream_that_is_silent_for_three_intervals_before_accepted_ends_the_keyed_call_and_is_not_sent_again` waits with `began: 2`, which is the timer the SDK arms after it has read the keepalive. The Rust harness clock and driver, the Java driver, and the protocol text carry it; the TypeScript and Python drivers carry the same few lines.

The zero `advance` is not adopted in any scenario. The two other steps that follow a `send` with an `asleep`, the two of `a_result_the_node_asks_for_again_is_sent_after_a_backoff_that_doubles_and_not_at_once`, are left as they are: they share the syntax and not a mechanism that can occur in the Java SDK, which arms the retry timer once for each acknowledgement and for a moment that does not change. Each other port answers that about its own arming.

`three_missed_keepalives_break_the_stream_and_the_call_is_re_attached` is not changed either. The Java driver keeps its fix, which reads the next command only once the one before it is done or has begun to wait, and the scenario stays racy for any port whose driver does not.

## Consequences

This is a workaround for a defect of the harness that remains. The defect is in what the count since the last `advance` means: it counts the timers that were created, and `asleep` reads it as the waits that are outstanding or done, so any timer an SDK cancels leaves a phantom in it. The root fix is that a dropped timer stops counting toward it, the way an ended one does not. It is better than any workaround, and it changes the meaning of every `asleep` in every port: a scenario that today completes through a timer armed and dropped would hang under it, and nothing has measured that across the suite. It is the owner's decision and is not made here. No SDK was corrected by this change.

`began: n` asks every port to arm a new timer each time it waits for a frame, so that the total moves from 1 to 2. The scenarios that count `ended` of a name already ask it; an SDK that kept one timer and moved its deadline would stay at 1 and the step would never complete. The protocol text says so.

No scenario used `ms: 0` before, and none does now; each port that ever adopts the zero `advance` confirms its own `advance` accepts it and clears the count.

Because the scenario changed, every port's suite is played again against it.

## Alternatives considered

- A zero `advance` before the `asleep`: it fixes the first mechanism and not the second, and pays assertion strength.
- A Java-only clock that stops counting a dropped timer: Java would pass where the other ports still race, which hides a shared defect behind one port's green.
- The root fix now: unmeasured against the suites of four ports.
