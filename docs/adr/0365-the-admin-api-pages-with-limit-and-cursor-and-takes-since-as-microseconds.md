# 0365. The Admin API pages with `limit` and `cursor` and takes `since` as microseconds

- Status: Accepted
- Date: 2026-12-14

## Context

[§29.1](../spec/29-control-plane.md) fixes `?cursor=&limit=`, a limit of at most 500 and a default of 50, and says nothing else about the query. A listing the Backend pages is passed its cursor; a listing it returns whole has to be paged by the API.

## Decision

One parser reads the query of every read: `cursor`, `limit` and the filters the route names, and nothing else. `limit` is a whole number from 1 to 500, 50 when absent. A parameter the route does not take, one named twice, and a filter or cursor that is empty are each a 400 problem naming the parameter. `since` is microseconds since the Unix epoch, the unit of every timestamp the API answers with. A cursor the Backend lists by is passed through unchanged, and the Backend's refusal of one it did not issue is a 400. A listing the API pages itself (nodes, revisions) pages by key: the cursor names the last key sent and the next page is the keys after it, so a change between two pages repeats and skips nothing that was there throughout.

## Consequences

`ostrel ctl` converts a human `--since 1h` to microseconds and the UI does the same, so neither the API nor its tests parse a date. Paging by key is the rule for the lists that arrive with the routes that need it; none of them is built yet.
