# 0458. An attached duplicate's admit span links to the call it joined from the record the attach already read

- Status: Accepted. Amends [0443](0443-the-call-and-attempt-spans-are-described-from-the-move-of-a-transition-and-one-read-of-the-calls-record.md)
- Date: 2026-12-15

## Context

An attached duplicate read the joined call's record to take its policy values, and read it a second time before it
answered to make the span's link to the joined call's span. No decision covered the second read.

## Decision

The attach path takes the link from the record it reads for the values. A record that cannot be read ends the admission
as before; there is no separate read whose failure would drop the link.

## Consequences

An attached duplicate costs no extra Backend read for its span.
