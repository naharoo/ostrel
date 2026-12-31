# 0100. What the cancel, attach and responder scenarios pin where the spec is silent, and the two places a node did not follow it

- Status: Accepted
- Date: 2026-12-05

## Context

The scenarios of cancelling, attaching and responders ([§17](../spec/17-cancellation-detach-attach.md), [§18](../spec/18-responders.md)) found three places where the spec says nothing a node could follow, and two where a node of this release did not do what the spec says.

**A cancel by a party that may cancel and may not read.** [§17.2](../spec/17-cancellation-detach-attach.md) lets `authz.cancel` name parties that are not the Client that made the call, and fixes the rule for attaching and reading independently of it. The spec does not say what such a party is answered: the cancel `CallStatus` is where the call stands, which that party may not read.

**What a result whose acknowledgement was lost does.** [§18.6](../spec/18-responders.md) has the SDK retry delivery "until the attempt state is `GONE` or acknowledged" and says when a node asks for it (`retry: true`). It says nothing of an acknowledgement that never arrives on a Session that stays open.

**A result for an attempt the reaper ended.** [§13.5](../spec/13-retries-redelivery.md) answers a late completion `AlreadyCompleted`, and an exact replay of the accepted one `Accepted` again. A result whose attempt lease expired is neither named.

**A node refused the replay.** `complete_attempt` refused every result of an attempt that had ended before the Backend saw it, so the replay [§13.5](../spec/13-retries-redelivery.md) and [§19.1](../spec/19-backend-abstraction.md) rule 3 require could not be answered. The Backend conformance test F81 had pinned the replay since M1.

**A drained responder lost its last frames.** [§18.1](../spec/18-responders.md) step 9 says handlers still running at the drain timeout are cancelled and reported `RESPONDER_FAILED/DRAIN_TIMEOUT`. The SDK queued that result and the deregistrations and returned, which cancels the rpc and everything it still held, so the call ended `RESPONDER_LOST` when its lease ran out.

## Decision

**A cancel the rule allows is applied, and a party that may not read the call is answered `NOT_FOUND`.** The answer names no more than a refusal does, so a party that may stop a call it may not attach to learns nothing of it from the status; it learns that the call stopped only from the call. This never weakens a guarantee: the opposite, answering it the status, would show a call to a party the fixed attach rule keeps from it. The scenario `a_client_the_cancel_rule_does_not_name_is_told_the_call_is_unknown_and_the_call_runs_on_while_a_client_it_names_stops_it` pins both halves. The maintainer may want the cancel to answer the operator more; that changes the answer of the Cancel rpc and is a product decision.

**A result whose acknowledgement was lost is not sent again on a Session that stays open.** The next `HeartbeatAck` lists the attempt `GONE`, the SDK drops it and frees its credit, and the call ends once with the result the node accepted. A Session that breaks resends every result the node did not acknowledge when it registers again. The scenario `a_result_whose_acknowledgement_was_lost_is_not_sent_again_on_the_session_and_the_next_heartbeat_ack_frees_the_credit` pins the counts of the frames and that the responder, which has one credit, serves the next call.

**A result for an attempt whose lease the reaper ended is answered `accepted: false, retry: false`, and the call keeps `RESPONDER_LOST`.** A heartbeat that lists the attempt is answered `GONE`.

**A result the Session claimed is the Session's after the attempt ended, and the Backend decides.** `complete_attempt` no longer refuses an ended attempt; the exact replay is accepted again, a different result of a completed call is `AlreadyCompleted`, a result for an attempt the Backend no longer holds is `Gone`. The responder is told "not accepted, do not retry" in the last two, as before.

**A drained responder closes what it writes and waits for the node to end its side**, for two seconds at most, so that the results of the handlers it stopped and its deregistrations are on the wire when it returns.

## Consequences

`known_limitation_a_replayed_result_is_counted_again_because_the_port_does_not_say_it_was_a_replay` ([M2.md](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md), M2-1a) now also covers a cancel of a call that already ended: a node counts it as one more call that ended, and the scenarios that read `ostrel_calls_total` after such a cancel would see it, so they read the call instead.

A scenario that holds a call `QUEUED` needs a responder whose advertised credits stay what they were when it registered, so it runs on a heartbeat of two minutes; the credits a responder advertises are what a node dispatches on, and a responder that spent its last credit is advertised with none after its next heartbeat, so a call dispatched then is `OVERLOADED`, as [§11.5](../spec/11-call-lifecycle.md) says.

## Alternatives considered

- **Answering the operator the status of the call it stopped.** It tells the party what it did, and shows it a call it may not attach to. Rejected for this release.
- **Having the SDK send a result again when no acknowledgement came within a heartbeat.** A result cannot be lost on a stream that stays open, and the node already says `GONE`. Rejected.
