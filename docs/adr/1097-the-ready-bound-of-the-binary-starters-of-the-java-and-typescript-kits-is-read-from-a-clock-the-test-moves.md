# 1097. The ready bound of the binary starters of the Java and TypeScript kits is read from a clock the test moves

- Status: Accepted
- Date: 2026-12-21

## Context

The last two places in the two kits where a test waited for elapsed time were the tests of a node that never becomes ready. The Java binary starter read its deadline from `Instant.now()`, and the TypeScript kit's `untilSaid` armed a `setTimeout`, so their tests handed the code a bound of 400 ms and waited for it. Their outcome was deterministic, but a test that gives the code a real bound can fail on a slow machine in the tests that expect the node to be ready, and a negative read from real elapsed time is what the determinism skill forbids.

## Decision

**The Java `BinaryStarter` takes the `PollClock` the container starter already takes**, real in the kit, moved by the test. The fake process takes the clock's time as a real process does: a silent one takes the whole remaining bound, and a talkative one takes its pace per line.

**The TypeScript `untilSaid` takes a `Deadline`**, an interface of one method that arms a bound and returns what stops it. `OstrelNode.start` gives it the real one; the kit's own tests start a node through `startOnADeadline`, which the package does not export, and elapse a `ManualDeadline`.

What the tests assert is unchanged. A negative that depends on the node having said what it will say is pinned where the order can be built, in the tests of `untilSaid` that feed its lines before the bound runs out and after. The two tests of a node whose ports answer and which has not said it is ready elapse the bound only once the kit has taken in a line the fake printed after its control port answered a request, so that a kit that took the port, or its lines, as ready has done so first. A kit that probes the port over HTTP races the kit's reading of that last line: the tests failed against such a kit every time they were run, and that is evidence and not an ordering.

## Consequences

No test of either kit waits on elapsed time any longer. The published `NodeOptions` has no field for it.

## Alternatives considered

- **A longer real bound for the tests that expect a node to be ready.** It hides the dependence and does not remove it.
- **Waiting for a marker file the fake node writes after its output.** It orders the fake's writes and not the kit's reads of them, which is the order the test would need.
