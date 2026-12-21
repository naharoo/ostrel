# 1048. A third clause on `asleep` for the result-retry steps was proposed, measured and not built, because the steps assert that the retry timer is armed on every port

- Status: Accepted
- Date: 2026-12-20

## Context

[1045](1045-asleep-can-wait-for-the-total-of-timers-that-began-so-that-a-scenario-names-the-timer-it-means-and-a-stale-or-still-asleep-one-cannot-answer-for-it.md) gave `asleep` the argument `began`, because the count it already had answered two different questions. A reading of the TypeScript and Python responders by the assembly review then said that the two `asleep` steps on `sdk-session-result-retry` in `a_result_the_node_asks_for_again_is_sent_after_a_backoff_that_doubles_and_not_at_once` could be answered by a timer other than the one they mean. Both ports build a new timer on each pass of their session loop while a retry is due and drop every pending timer at the end of the pass, so each pass counts one more `began`. Neither `began` nor a zero `advance` identifies the moment the step means on such a port, because the re-arming is legitimate and not a leak. A third argument, `armed: n`, completing once `n` timers of the name are asleep now, was proposed for it.

The reading was not a measurement, and a clean run of the scenario cannot tell a sound step from one that asserts too little. Two measurements were made before anything was built, with their predictions written first (`predict-resultretry.txt`).

## Decision

No clause is added. `asleep` keeps `count` and `began`, and the scenario is unchanged.

- Does the outcome ever change: the scenario was played 40 times per port in each of two settings on a clean archive of the committed content (TypeScript and Python, 160 plays in all), and failed 0 times. The two settings were four busy loops on twelve cores against none; the first made Python 13% slower, so they are one condition and not two. This shows only that the outcome did not change.
- Does the step assert that the retry timer is armed: in a copy of each SDK that never arms the result-retry timer in the session loop, the scenario was played 5 times per port, after the unmutated copy had passed once in the same archive. All 10 plays failed at `step 17 (completes z_first_retry)`, the completion of the first `asleep`, and none at the later `expect` of the resent result. The step blocks until the bound expires, which is the assertion holding: with no timer armed it can never complete. The artefact the TypeScript driver loads had no retry sleep left (counted from the host, and its newest file was written before the plays), and the Python install resolved to the mutated tree.

So the mechanism was read right and the consequence wrong. The re-arming and the dropped timers counted as begun are real in both ports; on this scenario they do not reach the outcome, and the steps assert something on every port.

## Consequences

Nothing is built and nothing is owed. `began` stays as [1045](1045-asleep-can-wait-for-the-total-of-timers-that-began-so-that-a-scenario-names-the-timer-it-means-and-a-stale-or-still-asleep-one-cannot-answer-for-it.md) left it: it answers a different question from `count`, the total of timers that began against how many are asleep or began since the last `advance`, and a scenario author reaches for `began` when the SDK re-arms after reading a frame the scenario sent.

A scenario that sits differently against the same behaviour could meet it. A port that re-arms per pass counts a dropped timer as begun, so any step that waits on a total or on the count since the last `advance` of a timer re-armed each pass reads the passes and not the state. That is the same defect named in 1045, and its root fix, that a dropped timer stops counting as begun, is still the owner's decision.

The two measurements have limits. The loop is about the outcome and is silent on strength; the mutant removes one arming and shows the first `asleep` step depends on it, and says nothing about the second step. The load arm of the loop did not press.

## Alternatives considered

- `armed: n`: right if the measurement had shown the step vacuous. It did not, and a vocabulary change across four ports is not justified by a reading.
- Weakening the steps: unnecessary, they assert what they were written to.
