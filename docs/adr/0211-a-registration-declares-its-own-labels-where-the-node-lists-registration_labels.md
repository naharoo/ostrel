# 0211. A registration declares its own labels where the node lists `registration_labels`

- Status: Accepted. Amends [0087](0087-one-session-for-every-contract-a-responder-serves.md)
- Date: 2026-12-09

## Context

[ADR 0087](0087-one-session-for-every-contract-a-responder-serves.md) put a responder's registrations on one Session, and the labels of a responder reach the node only in the `Hello`. The SDK therefore merged the labels of every registration into one set and refused a label two registrations declared, though a registration is `(client_id, session_id, group, ops[], capacity, labels)` and the Backend already stores `labels` for each registration, not for each Session.

## Decision

`Register.labels` (field 8) carries the labels of one registration. The capability is `registration_labels`, listed by the node in every `Welcome` and by the SDK in its `Hello`. The node reads the field only on a Session whose `Hello` lists it; the SDK sends it only to a node whose `Welcome` lists it.

On a Session that lists it, **a registration has the labels its `Register` declares and none of the `Hello`'s**, checked alone against the bounds an instance is held to (at most 16 labels, 256 bytes each name and value together, no empty name). A `Hello` that says the labels of every registration at once would give each registration the others', which is what a label per registration is for. A `Register` that breaks a bound is refused alone with `INVALID_ARGUMENT` and the exact message of the bound; the Session and its other registrations are unaffected, and a resume refuses it as it refuses any one registration. Two registrations of one Session may declare one key with different values.

On a Session that does not list it, the labels of a `Register` are not read and every registration keeps the `Hello`'s, as before.

The SDK's `Hello` says the labels of every registration as one where they fit one instance and none repeats a key of another, and none otherwise. Where the node does not list the capability and the labels cannot be said in a `Hello`, the responder ends at the `Welcome`, before it registers anything, with the refusal it always had (a label declared twice, or more labels than an instance may carry). A node that lists it makes no such refusal.

## Consequences

The labels of a registration are what its own `Register` says, so a registration with none has none on a node that lists the capability. Nothing selects or routes by labels yet: they are stored on the registration and kept by its attempts, and the row *Instance labels per registration* is closed. What shows or selects by them is for the work that builds zone-aware routing.
