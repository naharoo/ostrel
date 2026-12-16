# The sample cluster every prototype shows

All five prototypes render the same cluster at the same instant, so they compare like for like. The data follows the shapes of the Admin API (`docs/spec/29-control-plane.md` §29.1.1); the generator holds it in `_generator/data.py`.

**Instant.** 2026-12-16 14:32:08 UTC. Every time is shown relative ("12 s ago") with the absolute UTC instant in a `<time datetime>` and its tooltip.

**Signed in.** `mara.okafor`, roles `viewer`, `operator` (so: operator). A "Preview role" control in every prototype switches between viewer, operator and admin to show what each may do; it is a prototype aid, not a product feature.

## Nodes (Backend: Redis, Sentinel)

| Node | Version | Health | Connections | Sessions | Note |
|---|---|---|---|---|---|
| `n_0193a1f0-2b3c-7d4e-9f50-61a2b3c4d5e6` | 1.4.2 | alive | 412 | 7 | |
| `n_0193a1f4-8c21-7a03-b6d4-0e9f1c2a3b47` | 1.4.2 | alive | 398 | 6 | |
| `n_0193a1f9-1d77-7e58-8a2c-5b6e7f809a1b` | 1.4.1 | alive | 377 | 5 | still on the previous release: a rolling upgrade is half done |

Listeners: `public-grpc` (grpc, `0.0.0.0:8443`, expose `public`, client auth, user auth, TLS), `public-http` (http, `0.0.0.0:8080`, expose `public`, client auth, user auth, TLS), `internal-grpc` (grpc, `0.0.0.0:9443`, expose `internal`, client auth, TLS).

## Contracts

| Package | Revision | Ops | Deprecated | Last push |
|---|---|---|---|---|
| `acme.billing.v1` | 7 (forced) | 4 | 0 | `p.santos`, 2 h ago |
| `acme.orders.v1` | 12 | 4 | 1 | `ci:orders-pipeline`, yesterday |
| `acme.inventory.v1` | 4 | 3 | 0 | `ci:stock-pipeline`, 3 d ago |
| `acme.notify.v1` | 3 | 2 | 0 | `ci:notify-pipeline`, 9 d ago |
| `acme.legacy.v1` | 2 | 2 | 1 | `j.lindqvist`, 41 d ago |

The diff shown is `acme.billing.v1` revision 7 against 6: one breaking change (`FIELD_DELETED` on `acme.billing.v1.Invoice.legacy_ref`, which is why the push was forced) and seven structural changes.

## Ops and groups

- `acme.billing.v1.Invoices/Issue` — unicast, at-least-once, `TARGETED` by tenant region, inspectable. Groups `invoicing-eu` (4 registrations, **0 advertised credits**, 48 attempts running, `group_max_in_flight` 48 from a group override) and `invoicing-us` (2 registrations, 12 credits).
- `acme.orders.v1.Orders/Create` (at-least-once), `Orders/Get`, `Orders/Cancel`, `Orders/Watch` (request-stream, deprecated) — group `orders`, 6 registrations on all three nodes.
- `acme.inventory.v1.Stock/Reserve`, `Stock/Release`, `Stock/Recount` (Broadcast, collect `ALL`) — groups `stock-eu`, `stock-us`, `stock-apac`.
- `acme.notify.v1.Mailer/Send`, `Push/Fanout` — group `mailer`.
- `acme.legacy.v1.Ledger/Post` — **INVALID** (`ALO_REQUIRES_UNARY`: it is a stream-request op whose delivery is at-least-once under the current config); `Ledger/Stream` deprecated, no registrations.

## What is going wrong

1. **`invoicing-eu` has no free credits.** All four registrations report 0 advertised credits; 48 of 48 places are taken. Calls to `Invoices/Issue` pinned to that group queue (37 queued and rising), some back off after `OVERLOADED`, one already ended `OVERLOADED` after 3 attempts. `invoicing-us` has credits but the op pins EU tenants to `invoicing-eu`.
2. **One op is INVALID** (`acme.legacy.v1.Ledger/Post`).
3. **One node runs 1.4.1** while the others run 1.4.2.

## Calls (14 in the list)

| Call | Op | State | Outcome |
|---|---|---|---|
| `c_0193a7e2-5f1c-7d42-b8e0-6c2f9a14d3b7` | `Orders/Create` | RUNNING | attempt 2 after `RESPONDER_LOST` (redelivery), progress 60 % — the detail page with **Cancel** |
| `c_0193a7e2-4a90-7c11-9d3e-2f8b7a6c5d40` | `Invoices/Issue` | COMPLETED | `OK` on attempt 2 after a retryable `APP_ERROR` — the detail page with **Reveal payload** |
| …and QUEUED, BACKOFF, WAITING, RUNNING (Broadcast and request-stream) calls; ended `OVERLOADED`, `APP_ERROR`, `CANCELLED` (by `control:j.lindqvist`), `DEADLINE_EXCEEDED` (`ATTEMPT_TIMEOUT`), `RESPONDER_FAILED` (`INVALID_RESPONSE`) | | | |

## Audit trail

`call.cancelled`, `call.bulk_cancelled`, `registration.force_removed`, `payload.viewed`, `contract.pushed` (forced), `contract.deleted` (refused 409), `control.denied`, `call.cancelled` with outcome `unconfirmed`.

## States the prototypes show

- **Empty:** the Calls list filtered to a tenant with no calls (`calls-empty.html`).
- **Error:** the Backend did not answer (`error.html`, a 503 problem rendered as a page).
- **Forbidden:** Config and Audit as a viewer or operator (switch the preview role to admin to see them).
- **Loading:** the Dedup lookup while it asks.
