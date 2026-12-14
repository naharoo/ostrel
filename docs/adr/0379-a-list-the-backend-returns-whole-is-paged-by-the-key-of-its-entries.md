# 0379. A list the Backend returns whole is paged by the key of its entries

- Status: Accepted. Amended by [0400](0400-claims-of-earlier-adrs-the-code-did-not-bear-out-and-two-small-rules-of-the-read-side.md)
- Date: 2026-12-14

## Context

[ADR 0365](0365-the-admin-api-pages-with-limit-and-cursor-and-takes-since-as-microseconds.md) says the lists the Backend returns whole (`nodes`, `revisions`, contracts, ops) are paged by the API by key. The ops list is the first to be built.

## Decision

`ostrel_core::key_paging::page_by_key` sorts the entries by key, keeps those whose key is greater than the cursor's, and takes `limit`; `next` is the key of the last entry when more follow. The cursor is a key, not a position, so an entry added or removed between two pages, including the entry the cursor names, neither repeats nor skips another. A key is never empty.

## Consequences

The Backend's whole list is read for every page; these lists are small (a node's ops, contracts and nodes), and a Backend that paged them would need a port change. A cursor for a key-paged list is accepted whatever it names, where a Backend-issued cursor is refused when the Backend did not issue it.
