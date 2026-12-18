# 0682. A finished Broadcast call offers no reveal of a result

- Status: Accepted
- Date: 2026-12-17

## Context

The results of a Broadcast are the results of its branches, which the Admin API's payload route refuses ([DEFERRED](../DEFERRED.md)); the page offered a reveal that could only fail.

## Decision

A Broadcast call that is over offers no "Reveal result"; a running one still offers the request's reveal to an admin; a stream never offers one.

## Consequences

The UI never shows a button the route refuses. Showing a Broadcast's branch results stays deferred.
