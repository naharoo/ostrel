# 1330. A heartbeat batch locks the call rows only of the calls it reports for, and the attempt rows of all in one sorted order

- Status: Accepted. Amends [1316](1316-locks-are-taken-in-one-written-order-and-a-claim-never-waits-for-a-call-row.md)
- Date: 2026-12-30

## Context

`progress_attempts` locked the call rows of every entry for the whole batch, so a claim that met one of those calls passed it over although an entry that only renews a lease writes the attempt row and its expiry entry and nothing on the call row.

## Decision

- The call rows are locked only of the calls an entry reports progress for and of calls the batch names for more than one attempt, in the order of their ids. A renewal of a lease of a call named once and not reported takes no call row.
- The rows of the attempts the batch names are then locked in the order of their call, branch and attempt, before any is read, so two batches wait in one order.
- No cycle forms. The attempt rows are written by the functions that hold the call row of the attempt and write the attempts of that call alone (`complete_attempt`, `resolve_call`, `cancel_call`, `dispatch`, `back_off`, `stop_one`), and by this batch. The batch takes its call rows before it waits for any attempt row, holds no more than one attempt of a call whose row it does not hold, and takes the attempt row before the expiry entries of the attempt, the order every other writer takes them in. A holder of a call row that waits for an attempt row of that call waits for a batch that waits only for attempt rows of other calls and of later order, whose other holders hold only the rows of their own call.

## Consequences

A claim takes a call whose attempt only a renewal holds. A batch that reports progress, or names a call twice, still makes a claim that meets the call pass it over for the length of the batch, as 1316 describes.
