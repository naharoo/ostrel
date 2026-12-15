# 0445. The retry_scheduled and redelivered events wait for a dated record of them

- Status: Accepted. Amended by [0468](0468-the-record-says-whether-the-end-of-an-attempt-led-to-a-redelivery.md), [0469](0469-the-record-dates-each-retry-a-branch-scheduled-and-when-it-is-due.md)
- Date: 2026-12-15

## Context

The call span carries `cancel_requested`, `deadline_reached`, `retry_scheduled{delay}` and `redelivered`. At the end
of a call the record holds how many retries and redeliveries a branch made, but not when each was scheduled nor the
backoff delay it was given.

## Decision

The call span carries the first two events, from the cancel mark and the deadline of the record. The other two are
not made up from counts: they wait for the record to hold a dated entry per retry and redelivery, which is a change
of the Backend port with conformance tests on both adapters. The attempt spans of a retry or a redelivery are
siblings under the call span as the table says.

## Consequences

A trace shows every attempt of a retried call but not the delay between them. The gap is a DEFERRED row.
