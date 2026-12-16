# 0383. A registration carries the SDK its Session declared and a registrations listing filters by node

- Status: Accepted
- Date: 2026-12-14

## Context

`GET /registrations` shows each registration's node and SDK. The Backend port's `RegFilter` filtered by op and group
only, and a `Registration` did not hold the SDK: the node read it from the `Hello` and the RPC metadata, applied the
support window to it, and kept nothing of its name.

## Decision

- `RegFilter` gains `node`; a listing with it names the registrations bound to that node, and an absent `node` matches
  every registration. Both adapters filter in the listing itself (F372).
- `Registration` gains `sdk: Option<String>`, `<name>/<version>` as the Session declared it, none when it declared
  none. The Session's `Hello` and its RPC metadata are made to agree before a Session opens, so the SDK of the metadata
  is the SDK the `Hello` declared; the edge hands it to the Session's `ResponderInstance` and the core writes it with
  every registration of that Session (F373).
- The Redis adapter stores it as the `sdk` field of the registration hash, empty for none. A hash written before the
  field existed reads as none, so the layout version does not change.
- `/registrations` shows no Session id: it identifies a connection, which no listing needs.

## Consequences

Every listed registration says which SDK serves it, so an operator can find the responders on a deprecated SDK. A
registration that is re-bound by a resume takes the SDK of the Session that re-bound it.
