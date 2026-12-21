# 1097. The ready bound of the binary starters of the Java and TypeScript kits is read from a clock the test moves

- Status: Accepted
- Date: 2026-12-21

## Context

The last two places in the two kits where a test waited for elapsed time were the tests of a node that never becomes ready. The Java binary starter read its deadline from `Instant.now()`, and the TypeScript kit's `untilSaid` armed a `setTimeout`, so their tests handed the code a bound of 400 ms and waited for it. Their outcome was deterministic, but a test that gives the code a real bound can fail on a slow machine in the tests that expect the node to be ready, and a negative read from real elapsed time is what the determinism skill forbids.

## Decision

**The Java `BinaryStarter` takes the `PollClock` the container starter already takes**, real in the kit, moved by the test. The fake process takes the clock's time as a real process does: a silent one takes the whole remaining bound, and a talkative one takes its pace per line.

**The TypeScript `untilSaid` takes a `Deadline`**, an interface of one method that arms a bound and returns what stops it, real unless `NodeOptions.deadline` names another. The kit's own tests elapse a `ManualDeadline` once the kit is waiting on the node.

What the tests assert is unchanged. A negative that depends on the node having said what it will say is pinned where the order can be built, in the tests of `untilSaid` that feed its lines before the bound runs out and after; the end-to-end tests that start a fake node elapse the bound once the kit is waiting, and do not claim to have read the fake's whole output first.

## Consequences

No test of either kit waits on elapsed time any longer. `NodeOptions` gains a field that exists for the kit's own tests, as `Surroundings` does in the SDK.

## Alternatives considered

- **A longer real bound for the tests that expect a node to be ready.** It hides the dependence and does not remove it.
- **Waiting for a marker file the fake node writes after its output.** It orders the fake's writes and not the kit's reads of them, which is the order the test would need.
