# 0211. A registration declares its own labels in its `Register`

- Status: Accepted. Amends [0087](0087-one-session-for-every-contract-a-responder-serves.md). Amended by [0676](0676-an-invocation-that-prefers-instance-labels-is-kept-from-the-registrations-without-them-for-a-wait-and-then-taken-by-any.md)
- Date: 2026-12-09

## Context

[ADR 0087](0087-one-session-for-every-contract-a-responder-serves.md) put a responder's registrations on one Session, and the labels of a responder reached the node only in the `Hello`. The SDK therefore merged the labels of every registration into one set and refused a label two registrations declared, though a registration is `(client_id, session_id, group, ops[], capacity, labels)` and the Backend already stores `labels` for each registration, not for each Session. Ostrel has no deployed node or SDK, so no peer needs the `Hello` to carry them.

## Decision

`Register.labels` (field 8) is the only place labels travel. `Hello.instance_labels` is removed and its field number and name are reserved. There is no capability.

A registration has the labels its `Register` declares, checked alone against the bounds an instance is held to (at most 16 labels, 256 bytes each name and value together, no empty name). A `Register` that breaks a bound is refused alone with `INVALID_ARGUMENT` and the exact message of the bound; the Session and its other registrations are unaffected. A resume re-binds each registration with the labels its `Register` carries and refuses one that breaks a bound as it refuses any one registration. Two registrations of one Session may declare one key with different values.

In the SDK a label declared on a registration (`Serve::label`) is that registration's. A label declared for the whole responder (`Serve::responder_label`) is a convenience: the SDK puts it in every `Register`, and a registration's own value of the same name wins. The bounds are checked on what each `Register` carries.

## Consequences

The labels of a registration are what its own `Register` says, so a registration with none has none. Nothing selects or routes by labels yet: they are stored on the registration and kept by its attempts, and the row *Instance labels per registration* is closed. What shows or selects by them is for the work that builds zone-aware routing.
