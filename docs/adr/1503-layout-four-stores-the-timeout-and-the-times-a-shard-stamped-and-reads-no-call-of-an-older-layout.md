# 1503. Layout four stores the timeout and the times a shard stamped, and reads no call of an older layout

- Status: Accepted
- Date: 2026-12-27

## Context

The call a Backend stores carries the timeout it was admitted with and the times its own clock stamped ([1504](1504-the-times-of-a-call-are-stamped-by-the-shard-that-stores-it-from-a-duration.md)). The stored shape changes.

## Decision

`LAYOUT_VERSION` goes from 3 to 4. A node migrates from layout 3 by writing the version; it keeps no shim that reads a call or an admission answer of layout 3.

## Consequences

A rolling upgrade is not supported across this change: the calls of layout 3 are not read by layout 4. A call of layout 3 that a layout 4 Redis adapter finds stored (it has no `timeout` field) is answered as an unexpected reply of `admit`, never as a replay or an admission of a new call; the unit test of the admission pins that answer. A node of layout 4 refuses a Backend of a newer layout as before.

## Alternatives considered

A shim that reads the old shape was rejected: it would keep a second shape of the call alive for a window of calls that last less than their timeout.
