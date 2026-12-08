# 0146. A report held back by the window is sent by waking the stream when the window opens, which reads the call once

- Status: Accepted
- Date: 2026-12-07

## Context

A report that changes inside the window of the last frame cannot be sent at once, and a stream that sleeps until its next poll or notification could hold it for as long as nothing wakes it: the last report before a long silence would never reach the caller.

## Decision

A wake that finds a report held back by the window shortens the stream's sleep to the rest of the window. The stream then reads the call once, as any wake does, and sends the latest report that read finds, which wins over the one held. The timer does not send what the stream holds, because a fresher report may exist and the read is the only fact; and the read happens at most once per window, so the Backend is never polled faster than the poll interval except by that one read.

## Consequences

- A held report is delayed by at most one window plus the read.
- A clock that moved back holds a report for one window at most.
