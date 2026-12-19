# 0814. A reopened Redis pub/sub connection takes the turn of its connection, and no test pins the turn; the poll covers a subscription missed

- Status: Accepted
- Date: 2026-12-19

## Context

The subscribe, the unsubscribe and the close of a dropped subscription are pinned with the turn of their connection held outside (`notifications_test.rs`), and `turns_test.rs` pins that a connection that reopens takes only its own turn. The reopening of a connection (`keep_open` in `notifications.rs`) takes its turn between the connect and the attach, and no observable point shows it waiting: a reopening that took none would pass every test.

## Decision

- No seam is added at the reopening. A hook between the connect and the attach would be a test-only seam in the Backend's production path, for a rule that has one line of code and no branch.
- What the turn guards is a subscription change that lands between the list of channels the reopening reads and the attach; if that were missed, the party of that channel is served by its poll, which rule R3 makes the guarantee and a notification only a hint.
- The row is deleted.

## Consequences

A defect there would cost a missed hint, answered by the poll, and no test would name it. This is accepted for a line that has no second path.
