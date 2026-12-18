# 0585. The fetch of an issuer's keys runs in a task of its own, and the requests that need it await the one in flight

- Status: Accepted
- Date: 2026-12-16

## Context

`JwksCache` recorded its attempt before it awaited the fetch, in the future of the request that started it. A call that hyper drops when its client disconnects, mid-fetch of a cold cache, left an attempt recorded and no keys, so every token of the issuer was refused with `KeysUnavailable` until `min_refetch_interval` had passed. Not recording the attempt would let a flood of dropped calls fetch without limit.

## Decision

- A fetch runs in a spawned task that keeps its keys, ends the flight and publishes its outcome whether or not any request still waits. Dropping the request that started it cancels nothing, so an attempt always has its result, and `min_refetch_interval` runs from it.
- One fetch is in flight per key set. A request that needs a fetch while one runs awaits that flight and judges again by what the cache then holds, so a flight that succeeded answers it and one that failed leaves it `KeysUnavailable`. A lookup that holds its `kid` is still served at once.
- The attempt and the flight are recorded together under one hold of the cache's state, so no request decides on a stale reading.
- `warm` and `refresh` join the flight in flight; a `refresh` after it makes its own fetch.

## Consequences

A fetch is bounded by the fetcher's own timeout, not by the lifetime of a request, and a node that stops holds no cache whose task it could cancel: the task ends with the process. A waiter whose starting request was dropped now gets the keys instead of `KeysUnavailable`, which the test that pinned the old answer now says.
