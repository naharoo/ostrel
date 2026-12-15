# 0425. A bulk cancel is bounded in the calls it looks at as well as in the cancels it makes

- Status: Accepted. Amends [0404](0404-a-bulk-cancel-is-bounded-by-a-cap-and-its-record-says-how-far-it-got.md)
- Date: 2026-12-15

## Context

[ADR 0404](0404-a-bulk-cancel-is-bounded-by-a-cap-and-its-record-says-how-far-it-got.md) bounded a bulk at 1,000
cancels made and said its wait was bounded by 1,000 Backend round trips. That is false: a call found finished or
already stopping costs a listing slot and a Backend round trip but uses none of the cap, and the default filter
names the calls in progress, which includes the stopping ones. A repeat of the request, which 0404 tells the
operator to make, walks every call the earlier requests left stopping before it reaches a new one, so
`ostrel ctl calls cancel-bulk --all` over running calls with a long `stop_grace` is quadratic.

## Decision

- One request also looks at **at most 10,000 calls**, whether or not its cancel changed them. It ends at
  whichever bound it meets first and answers `more` when calls of the listing are left unread.
- The cap of 1,000 still counts cancels this bulk made and nothing else: calls found stopping or finished before
  fresh ones do not use it.
- A listing does not say whether a cancel was already requested, and a Backend listing is not extended for this,
  so a call found stopping is still sent its replay cancel and counted as looked at. The bound of calls looked at
  is the only bound on that work.
- `ostrel ctl calls cancel-bulk --all` asks again after one request that cancelled none and said `more`, since
  that request may have ended at the bound of calls looked at; it stops with an error naming the stall at the
  second such request running.
- ADR 0404's consequence "bounded by 1,000 Backend round trips" is corrected: a request makes at most 10,000
  Backend cancel round trips.

## Consequences

- A request's work is bounded, but a bulk over a pile of stopping calls larger than 10,000 cancels none and
  says `more` every time until they finish; `--all` reports that instead of looping.
- The record carries `more=true` when either bound ended the request.
