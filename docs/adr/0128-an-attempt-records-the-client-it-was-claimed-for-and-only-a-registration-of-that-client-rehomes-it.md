# 0128. An attempt records the client it was claimed for, and only a registration of that client rehomes it

- Status: Accepted
- Date: 2026-12-06

## Context

A heartbeat or a resume takes an attempt over (it renews the attempt and moves it to the reporting Session and node) only if the Session is the attempt's own or holds the registration the attempt was claimed through ([§18.2](../spec/18-responders.md), [ADR 0119](0119-selection-weighs-a-groups-room-a-foreign-resume-is-refused-and-a-session-takes-over-only-the-attempts-of-its-registrations.md)). "Holds the registration" compared only the `reg_id`. `register` refuses another client's `reg_id` only while the stored registration is live, so once the registration's lease had lapsed or its owner had deregistered, any client could register that `reg_id` and then hold, and be sent the fast-path cancels of, every attempt still running through it; the core's holder check on a result follows the attempt's Session, which the takeover had moved, so it could answer them too.

## Decision

**The attempt records its owner.** A claim copies the claiming registration's `client_id` onto the attempt record (`AttemptRecord::client_id`; the Redis attempt JSON field `client`). It never changes afterwards.

**The holder check compares it.** In both Backends, `progress` takes an attempt over for a Session that is not the attempt's own only if the Session holds a live registration under the attempt's `reg_id` **and** that registration's client is the attempt's client. Any other Session is answered `Gone`, and nothing changes: no lease, Session, node, `AttemptLease` entry or progress. This is the only place a Backend checks who holds an attempt: `complete`, `resolve` and the core's holder check on a result follow the attempt's Session, which only `progress` moves, so closing the takeover there closes it for results, failures and lease extensions too. Conformance F220 and F221 pin the lapsed and the deregistered `reg_id`, F222 that the owning client registering its lapsed `reg_id` again still takes its attempts over.

**`register` is unchanged.** [§18.2](../spec/18-responders.md) refuses another client's live `reg_id`, and says nothing of a lapsed or deregistered one: that `reg_id` is free, and registering it gives the new client a registration, not the old client's attempts. Refusing it for as long as an attempt claimed through it lives would make `register` look for attempts, a read the Backend keeps no index for, to protect nothing the attempt's owner does not already protect.

**An attempt stored without an owner** (one claimed before owners were recorded) is held by its own Session only: no registration takes it over, whichever client registers. Its attempt lease is at most the attempt's lease ttl, so the window in which an owner could have wanted a resume closes within a lease of the last old node leaving. The safe reading wins over the convenient one: a foreign takeover is never accepted for want of a record.

## Consequences

- A Session that lost its attempt's registration to a lapse and then re-registers as the same client resumes as before; a stranger never does.
- `AttemptRecord` gains a field, and the Redis `call:{call_id}` attempt row returned by the scripts gains a last element. The stored layout stays 1: a new field in the attempt JSON is ignored by a node that does not know it, and a new node reads an attempt without it as owned by nobody.
- `reg_id`s are chosen by the node (UUIDv7), never by a responder, so a client that names a live `reg_id` of another client learns only what a refusal says about an id it had to guess.
