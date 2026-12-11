# 0219. An invocation no registration claimed within its queue expiry is selected a group again, avoiding the groups that did not claim it

- Status: Accepted
- Date: 2026-12-10

## Context

A group counts as live while any of its registrations holds its lease, so for up to a lease after the only
Responder of a group was killed, `ANY` selection can draw that group while another group serves the op. The call
is queued in a group queue no live registration claims, and at its queue expiry it ends `OVERLOADED`
([§11.5](../spec/11-call-lifecycle.md)) although a live group could have served it. The maintainer's answer
(M2-5 decision 2): an invocation no registration claims within the claim grace goes through group selection
again, avoiding the group that did not claim.

## Decision

- **Where.** The `Queue` reaper's handler of an unclaimed invocation (`expire_unclaimed`) selects again before it
  ends the attempt. Only an invocation of a unicast call that waits in a **group queue** and whose policy does not
  pin the group (`TARGETED`) is selected again. The invocation of a Broadcast branch is not: a branch belongs to
  its group ([§15](../spec/15-broadcast.md): each branch behaves like a unicast call pinned to its group, with its
  own queue expiry), so it ends as it did. An invocation in the unassigned queue is claimable by every group
  already. `PREFERRED` selects again within its preferred groups.
- **What it avoids.** Every group whose queue held this attempt's invocation until its expiry: the branch record
  keeps them in `passed_over`, in the order the invocation left them, and the core removes them from the
  membership before it selects. A new attempt (a retry or a redelivery) starts with none, so a group that did
  not claim one attempt is a candidate for the next.
- **Which group.** The selection of the call over the membership without the avoided groups (the same rule as at
  dispatch: groups with credits and room first, `ANY` drawn by the node's `GroupDraw`). The invocation moves only
  to a group that **advertises credits**: queueing behind a group that advertises none is no better than ending
  the attempt. With no such group the attempt ends as before: `OVERLOADED` or `NO_RESPONDERS`, through the retry
  rule.
- **The step.** One Backend resolution, `ResolveReason::QueueReselected { group, queue_expires_at }` on the
  attempt: the invocation leaves the queue of its group and enters the queue of `group`, `passed_over` gains the
  group it left, the attempt's `Queue` entry is due at `queue_expires_at`, and the new group is notified. It is
  applied once: it is `Stale` before the queue expiry has come, at or after the call deadline, once the invocation
  was claimed or the call moved on, and when sent again (the new expiry has not come). It is `Invalid` for a
  branch of a Broadcast, for an invocation in the unassigned queue, for the group the invocation already waits in
  at its expiry, for a continuation other than `Next::Final`, and for a time beyond the Backend's range. Nothing
  is written then.
- **What does not change.** The attempt number, the span id of the attempt, `retries`, `redeliveries` and the call's
  deadline. The new queue expiry is a claim grace after the Backend time of the reselection; at or after the
  deadline the deadline decides, as for every queue expiry.
- **Races.** A claim and a reselection of one invocation each read Backend time inside their one atomic step: a claim
  before the queue expiry takes the invocation and the reselection is `Stale`; at the expiry a claim takes nothing
  and the reselection applies. Two reselections, or two reapers handling one entry, make one move; the other is
  `Stale` and the node acknowledges its entry.

## Consequences

- A call drawn to a dead group ends `OK` in a live group after one claim grace, without waiting for the dead
  group's lease to lapse. With every live group avoided, or none, nothing changes.
- An unclaimed call can wait one claim grace more per group it is moved through, never past its deadline. A
  group that did not claim is not tried twice by one attempt, so the moves are bounded by the groups of the op.
- The Backend port changes (a resolve reason and a branch field), so both adapters and the conformance
  suite (F319 to F326) carry it. The layout is unreleased ([0191](0191-layout-1-is-unreleased-so-its-fields-change-freely.md)).

## Alternatives considered

- *Prefer a group whose registration was seen renewing.* The lease is the Backend's only signal of life, so this
  re-expresses the same fact; the reselection also covers a group that is live and does not claim.
- *Remember only the group that did not claim.* Two dead groups would pass the invocation to each other until the
  deadline, which turns an `OVERLOADED` that a retry could answer into a `DEADLINE_EXCEEDED`.
- *A new Backend method.* Every decorator of the port would carry it; a resolution already is "a node-produced
  outcome applied atomically, `Stale` when its target moved on".
