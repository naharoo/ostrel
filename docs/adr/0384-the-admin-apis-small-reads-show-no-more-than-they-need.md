# 0384. The Admin API's small reads show no more than they need

- Status: Accepted
- Date: 2026-12-14

## Context

`GET /nodes`, `/listeners`, `/clients` and `/dedup` list or look up things that sit next to secrets or to
payloads: a Listener names the files of its TLS, a Client holds a secret hash, a Dedup Record holds a request
hash and may sit beside a cached result. The spec names the routes and their roles; it gives no shapes
([ADR 0366](0366-admin-api-answers-are-camel-case-lists-are-items-and-next.md) fixes the common ones).

## Decision

- `GET /nodes` answers what `Backend::nodes()` returns: `nodeId`, `version` and `startedAtUnixUs`. A node's
  health, connections and sessions are left out, because the Backend holds none and no port is added for
  them; they come with the metrics package (a `DEFERRED.md` row).
- `GET /listeners` answers from the config the node started on: name, kind, bind, `expose`,
  `requireClientAuth`, `acceptUserAuth` and `tls` as a boolean, never the path of a certificate or key.
- `GET /clients` answers from the client registry through a `ClientSummary`: id, whether it is enabled, labels
  and the names of its methods (`client_secret`, `federation:<entry>`). A secret hash, a key and a URL of a
  method are never in the summary, so no serialiser can show them; the registry builds it by destructuring
  every field of a registered Client, so a new field does not compile until it is decided.
- `GET /dedup` answers a Dedup Record by its state, the call it belongs to and its times; never the request
  hash, a payload or a result.
- The lists page by key (`ostrel_core::key_paging`) as `/ops` does; the Backend does not page them.

## Consequences

A caller learns which Clients may authenticate and how, never the means. A field added to a Listener, a
Client or a Dedup Record is not shown until a change names it. The nodes list has no liveness columns until
the metrics package.

## Alternatives considered

A port method listing nodes with their connection counts: rejected, the counts are the node's own and the
metrics package publishes them.
