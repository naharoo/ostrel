# 0369. A calls filter names a time to list since

- Status: Accepted
- Date: 2026-12-14

## Context

[§29.1](../spec/29-control-plane.md) lists calls by `since`, which `CallFilter` lacked.

## Decision

`CallFilter.since` matches the calls admitted at or after a time. Both adapters filter on it: the memory Backend in its matching, Redis in the listing script, which takes a flag and the microseconds after the tenant. Conformance F368 holds the boundary: a call admitted at the time is listed, one a microsecond earlier is not, and the filter narrows with the others and across pages.

## Consequences

A listing by time still scans the index it scans for the other filters; a time index waits for a measurement that shows the scan too slow.
