# 0385. The Admin API reads contracts from the latest revisions and their history from the Backend

- Status: Accepted
- Date: 2026-12-14

## Context

`GET /contracts`, `/contracts/{pkg}`, `/contracts/{pkg}/revisions` and `/contracts/{pkg}/revisions/{n}` list
what a node holds of a contract and what the Backend stores of its history. The spec names the routes; it gives
no shapes and does not say what a revision the node cannot read is.

## Decision

- `/contracts` and `/contracts/{pkg}` answer from the node's latest revisions (`LatestRevisions`), so they show
  what calls are admitted under now, with each op's validity under the node's config. `/contracts` is paged
  by package. An item is `package`, `revision`, `contentHash`, `pushedBy`, `pushedAtUnixUs`, `forced`,
  `opCount` and `deprecatedOpCount`; the detail adds `ops`, each `op`, `pattern`, `deprecated` and `valid`.
- `/revisions` answers from `Backend::revisions`, oldest first, paged by the revision number padded to ten
  digits, which is also its cursor, so that the order of the keys is the order of the numbers. An item is
  `revision`, `contentHash`, `pushedBy`, `pushedAtUnixUs` and `forced`; the change summary a push wrote is
  not shown. A package with no revision is a 404.
- `/revisions/{n}` is the detail of a contract, for revision `n`, read through `admitted_revision`: the
  latest when it is that one, else the stored revision, loaded once. A package the node does not hold, a
  revision never pushed, a revision retention removed and a stored revision that does not load are each a 404:
  the node cannot show what it cannot read. A number that is not a revision number is a 404 too.

## Consequences

A revision that no longer loads cannot be told from one that never existed; its cause is in the node's log.
`/contracts` shows a contract the Backend holds only once the node synced it.
