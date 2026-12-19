# 0816. The wait loop of a party begins at its first read, and the change stays though no benchmark shows its gain

- Status: Accepted. Amends [0646](0646-a-party-whose-call-is-not-over-is-not-held-for-its-watch-to-open.md)
- Date: 2026-12-19

## Context

[ADR 0646](0646-a-party-whose-call-is-not-over-is-not-held-for-its-watch-to-open.md) lets a party whose call is not over start its wait loop at its first read and no longer wait for its watch to open. Measured again on one tip, before against after, three alternating series of five runs on a quiet machine, no difference was shown at one call in flight or at 64, in p50 or in calls a second ([`benchmarks/m7.md`](../benchmarks/m7.md)); the 7 % gain first recorded was not one. It removes a wait the code shows and the benchmarks cannot see, and it cost two review findings (a lost stream wake, a redundant read). The pull request put keeping or reverting it to the maintainer.

## Decision

- Keep. The wait it removes is in the code: a call that was not over at its first read and ended before its subscription did was told after the subscription; the loop that begins at the first read tells it at once, and the read that follows the opening still closes the window between the first read and the open watch. The change has its tests and its two review fixes, and a revert would discard both to remove a behaviour no measurement shows to cost anything.
- The row is deleted.

## Consequences

No measured cost either way; the code says what it does.
