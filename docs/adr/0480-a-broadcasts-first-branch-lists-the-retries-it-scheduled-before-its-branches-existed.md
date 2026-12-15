# 0480. A Broadcast's first branch lists the retries it scheduled before its branches existed

- Status: Accepted. Amends [0469](0469-the-record-dates-each-retry-a-branch-scheduled-and-when-it-is-due.md)
- Date: 2026-12-15

## Context

A Broadcast can back off before its branches exist (a failure of the unclaimed first attempt of the call). Both
adapters recorded that retry on the head of the call and dropped it when the branches were dispatched, so the call
span missed the `retry_scheduled` event of each such retry. A conformance scenario on both adapters reached it and
showed the loss.

## Decision

- The dispatch of a Broadcast's branches copies the list the head scheduled onto the first branch, in the order they
  were scheduled. No other branch lists it, so the call, which lists the retries of all its branches, lists each such
  retry once.
- Memory copies it in the dispatch of the stored Broadcast. Redis copies the head's `retry_log` field into the first
  branch's own field in the dispatch script. No field or key is new, so the layout version does not move.
- Spans need nothing else: the call span's events already come from the lists of every branch, and an event names no
  branch.

## Consequences

- The first branch of such a Broadcast lists a retry it did not itself schedule. The Broadcast as a whole did, and
  no reader of the record needs to tell the two apart.
