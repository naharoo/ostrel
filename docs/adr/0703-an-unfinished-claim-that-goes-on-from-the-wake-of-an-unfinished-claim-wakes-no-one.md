# 0703. An Unfinished claim that goes on from the wake of an Unfinished claim wakes no one

- Status: Accepted. Amends [0652](0652-a-group-whose-registrations-cannot-take-a-backlog-claims-it-again-without-end.md)
- Date: 2026-12-18

## Context

[ADR 0652](0652-a-group-whose-registrations-cannot-take-a-backlog-claims-it-again-without-end.md) measured a claim herd that never stops: behind a backlog a group cannot take, every claim of a chain that stops at the bound ends `Unfinished` and wakes the next registration of its group, which starts a chain of its own from the head of the queue ([ADR 0196](0196-a-claim-starts-at-the-head-of-every-queue-unless-its-request-carries-a-continuation.md)), whose `Unfinished` claims wake others again. With ten registrations and 300 entries the chains overlap and sustain each other with nothing enqueued. The record named the cheap mitigation and left it unbuilt.

## Decision

The mitigation is built in the node's `QueueWakes`, where the wake is made, and nowhere else: the Backend, its claim scripts and the claim rules do not change.

- A wake records whether a claim that stopped at the bound (`ClaimOutcome::Unfinished`) made it. Every wake a notification, a hub that subscribed again, a claim that took something, or a hold passing a wake on makes is a plain wake; a wake an `Unfinished` claim makes is *fed by an Unfinished*. A wake that is passed on keeps what it was.
- A registration's claims form a *chain* while each stopped at the bound and the next goes on from it. The kind of a chain is fixed when it begins and nothing that arrives later changes it into an unfinished one: a chain begun by a wake fed by an `Unfinished` is an *unfinished chain*, and so is the claim that goes on from one of its claims with no wake of its own; a plain wake, a poll and a claim after credits returned begin a chain that is not. A fed wake that arrives while a chain goes on (while a claim of the registration is in flight, or before the next one begins) is absorbed by that chain: it reads on from its cursor, which covers what the fed wake stood for, and the chain keeps its kind. A plain wake that arrives while an unfinished chain goes on makes it a plain chain, so real work is never held back. A chain that ends (a claim that did not stop at the bound) is over, and the next claim with no wake begins a plain chain.
- An `Unfinished` claim of an unfinished chain wakes no one **when it passed over nothing another registration may take**: that is the herd, a backlog that no registration of the group may claim. A claim that took something wakes the next with a plain wake, so real work is never held back; an `Unfinished` claim of a plain chain wakes the next registration, whose wake is fed by an `Unfinished`.
- A claim that passed over an invocation another registration of the group may take (the Backend says so: one that avoids the registration's Session, or prefers instance labels it lacks) must see that invocation reach one of them, so its chain hands on the wake that began it, once: a final `PassedOver` claim, and an `Unfinished` claim of an unfinished chain that passed over such an invocation (`ClaimOutcome::UnfinishedPassedOver`), pass the chain's wake to the next registration that has not had it, each registration once. Without that, behind a backlog of more than the bound of entries the call would wait for the claim tick of the registration that may take it.

One plain wake behind a backlog nobody of the group may take therefore costs one registration's chain, which wakes each of the other registrations while its own claims stop at the bound, and each of theirs reads the backlog and wakes no one: with four registrations and a chain of four claims, exactly 16 claims, then silence (`a_backlog_no_registration_of_the_group_can_take_is_read_by_a_bounded_number_of_claims`). A chain of k claims that stop at the bound reaches at most k - 1 other registrations, so a plain chain that ends sooner than the group is large leaves the rest to the notifications and the claim tick. When an invocation behind the backlog is for some registrations only, the wake travels round the group one registration at a time until one of them may take it (`the_registration_that_may_take_what_lies_behind_a_backlog_is_woken_without_waiting_for_a_tick`). A wake is never lost: a registration that is woken claims, its chain reads the queue to its end, and anything the group could take it takes or hands the wake on for.

## Consequences

The herd no longer feeds itself through the wake; that it no longer sustains itself under the benchmark of [ADR 0652](0652-a-group-whose-registrations-cannot-take-a-backlog-claims-it-again-without-end.md) is measured by the milestone's benchmark package, not here. The total work of one chain behind a backlog (N/256 scripts per registration woken) is unchanged, and so is the Backend's no-cursor design; an index of what a group may take stays the structural fix the record named. Empty claims were looked at while the claim scripts were open and no change that keeps every claim conformance row was found: the scripts cannot know before reading a queue that it holds nothing for the claimer, and the only index that would say so is the one the record names.

## Alternatives considered

- A cursor or an index of what a group may take, in the Backend: the structural fix, a redesign of the queues, still recorded as such.
- Waking no one on any `Unfinished`: a chain whose first claim stops at the bound would leave the registrations that could take what lies behind it to the poll.
