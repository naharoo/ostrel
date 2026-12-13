# 0232. The Session conversation runs its Backend steps concurrently, and the loop alone books them

- Status: Accepted; amended by [0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md) where it batches the appends of a stream and, for a stream step's Backend failure, by [0251](0251-a-stream-that-ends-is-ended-by-the-backend-and-both-sides-are-told-by-the-paths-a-stop-already-takes.md) (which ends that stream and not the Session; 0247 decision 8b is superseded)
- Date: 2026-12-11

## Context

One Session serves one Responder, and its conversation handles one frame at a time: every claim, result recording and
heartbeat awaits the Backend inline before the next frame is read. Timed on the `ostrel` binary at 64 calls in flight on
Redis, the loop spent 95.5 to 96.0 % of its life inside such a step (the claim 56 to 57 %, the result 37 to 38 %), and
about 48 % of its claims returned nothing ([`benchmarks/m3.md`](../benchmarks/m3.md)). Milestone decision 4 asks that one
Session run its claims, reports and heartbeats concurrently while the frames of each invocation keep their order, and
decision 5 that the stream frames of the Session ([§23.4](../spec/23-edge-grpc.md)) be in the model, so that M3e plugs them in
without redesigning it. This ADR is that design; [0233](0233-a-use-case-that-awaits-the-backend-is-three-steps-and-only-the-first-and-last-touch-the-sessions-state.md) is
how the use cases are cut to allow it.

Every ordering the one-at-a-time loop gives for free, and the test that pins it (a rule that holds today passes on
arrival and is kept):

| Rule | Pinned by |
|---|---|
| a claim's invocations are written before the result of any of them can be read | `an_invocation_is_claimed_as_soon_as_a_registration_has_credits`, and the claim being booked before its frames are written |
| a result is acknowledged after it was recorded | `a_result_is_acknowledged_only_after_it_was_recorded` |
| two reports of one attempt are recorded in the order sent and acknowledged in that order | `a_second_result_of_an_attempt_is_recorded_after_the_first_and_acknowledged_after_it` |
| a deregistration comes after the claim of its registration that was in flight | `a_deregistration_waits_for_the_claim_of_its_registration_that_is_in_flight` |
| `Drained` is the last frame of what was in flight when `Drain` was read | `drained_follows_the_acknowledgement_of_a_result_that_was_being_recorded_at_the_drain`, `a_claim_held_open_when_the_drain_arrives_sends_its_invocations_before_drained` |
| after `Drain` no claim begins, and a claim whose answer is unknown is repeated before `Drained` | the existing `a_claim_whose_answer_was_lost_*` tests |
| a stop of an attempt is told after the invocation that took it | `the_cancel_of_an_attempt_whose_claim_is_in_flight_is_sent_after_its_invocation` |
| the progress of an attempt and its result are handled in the order read | `a_heartbeat_that_names_an_attempt_waits_for_the_result_of_it_read_before`, `the_result_of_an_attempt_waits_for_the_heartbeat_that_names_it_read_before` |
| one heartbeat is in flight at a time, answered in order | `one_heartbeat_is_in_flight_at_a_time_and_is_answered_in_the_order_sent` |
| a claim in flight when the registration is given up still delivers | `a_claim_held_open_while_a_heartbeat_finds_its_registration_gone_still_delivers_its_invocation` |
| a node drain, an expired token and a half-close write what is in flight first | `a_claim_held_open_when_the_node_drains_is_written_before_go_away` and its four siblings |
| a registration is answered before the next frame is handled | `one_session_may_register_more_than_once` |
| a grant never adds credits the capacity does not allow | `grant_more` in `credits_test.rs`; the credits are only changed by the loop |
| the stream frames of one invocation (M3e): items in `seq` order, a half-close after the last item, a result after the half-close it answers | none yet: M3e writes the tests; the rule below is the model they plug into |

## Decision

**One owner.** The conversation loop alone owns the Session's state (its registrations with their credits and in-flight
attempts, and its token) and alone writes frames to the Session's sink. Nothing else holds a reference to the state and
there is no lock on it.

**A step is the Backend part of a use case.** A claim, a result recording and a heartbeat are each cut in three
([0233](0233-a-use-case-that-awaits-the-backend-is-three-steps-and-only-the-first-and-last-touch-the-sessions-state.md)): what is read from the
state before the Backend is asked, the Backend call, and what is booked in the state from its answer. The loop does the
first and the last, in one turn each and never across an `await`; the middle one runs as a task of the Session's `JoinSet`,
beside the loop and the other steps. A step's answer comes back to the loop, which books it and then writes the frames it
produced. Frames are therefore written one step's answer at a time, in the order the steps finished, by the one writer.

**What runs concurrently:**

- claims, one at a time per registration (a registration numbers its claims, and a repeat of one whose answer is unknown must
  carry the same id), and claims of different registrations at once;
- the recording of results, one at a time per attempt, and those of different attempts at once;
- a heartbeat: its lease renewal and its progress report, one heartbeat at a time (the progress of a pass that was not
  answered is sent again by the next, which needs the passes in order);
- the lookup of an invocation's types stays with the loop, awaited when the invocations a claim took are written.

**What stays on the loop, in order, awaited inline:** registration and resume, deregistration, the read of a stop,
`ReAuth`, a grant, a `Drain`, and the writing of frames. They are short or rare, and they change what the steps are
about (registrations, token), so each begins only when no step it depends on is in flight:

- a registration or deregistration of `reg_id` first lets the claim in flight of that registration end and books it, so a
  claim is never booked into a registration that is gone and a deregistration is never answered before the
  invocations its claim took were written;
- the loop does not read the next frame while it waits for that claim, which is bounded by one Backend call.

**What keeps its order:**

- the frames of one invocation: a claim is booked and its invocation written by the loop before any report of that
  invocation can be read, because the responder only learns of the invocation from that write;
- a result is acknowledged after it was recorded and booked: the ack is written by the loop from the answer of the
  recording step, never by the step;
- reports of one attempt are kept in the order sent: a report of an attempt that has a step in flight waits, in the
  order it was read, and its step begins when the earlier one ends. The second report of an attempt that was recorded is then
  answered by the Backend as already completed, as it is today;
- a heartbeat is answered after its own renewal and progress were booked, and passes are in order;
- progress and result of one attempt are frames of one invocation and keep the order they were read in: a report and a
  heartbeat that names the same attempt are begun in the order read, the later waiting for the earlier to be booked, so
  a progress report sent before a result is never applied after it (the Backend would answer it `Gone` and lose it) and
  a `HeartbeatAck` never says `GONE` for an attempt before the ack of its result. The frames parked for this wait in one
  queue in the order read, and count against the bound;
- a stop of an attempt the Session does not hold while a claim is in flight may be for the attempt that claim took: it
  is kept and told after the claims in flight were booked and their invocations written, so a `CancelInvocation` follows
  its `Invocation` at once as it did when claims ran inline;
- `Drained` is written once no claim is unanswered or in flight and no other step is in flight; every invocation of a
  claim in flight when `Drain` was read is written before it, and no claim begins after `Drain`;
- the stream frames of M3e (items of one stream, a half-close after the last item, `STREAM_INTERRUPTED` as a call's last
  word) belong to the invocation: they are steps keyed by the attempt, as reports are, so that the frames of one
  invocation are handled in the order read, and different invocations proceed at once. This part builds the unary part of
  that rule (the per-attempt order); M3e adds the stream steps to it.

**Registrations stay inline.** The brief of this part lists registrations and deregistrations among the concurrent
steps; they are not. A registration and a deregistration change what every other step is about (the registrations
a claim reads, the credits it spends), they are rare, and each is one Backend call; they are handled by the loop in
the order read, a deregistration first letting the claim in flight of its registration end. Neither is on the path of a
call. The read of a stop (`stopped`, a whole call record), the lookup of an invocation's types and the resume of a
Session are inline for the same reason, and the cost of the first is the next part's to measure.

**The bound.** One Session has at most `STEPS_IN_FLIGHT` (16) steps in flight, of any kind. At the bound the loop reads no
frame and begins no claim until a step ends, so the Responder's sends wait on the transport's flow control and the
queue of work is the transport's, never an unbounded spawn. A step that ends is booked before a frame is read when both are ready (the loop's `select` prefers it: a
latency preference, since no ordering guarantee of this ADR depends on it), and the
loop starts waiting claims before it reads frames, so reports cannot keep a claim from beginning. 16 is far above what a
Session needs (a call's recording lasts about 0.5 ms on Redis, so 64 calls in flight need a few steps at a time) and keeps
the Backend's connections for the other Sessions of the node.

**Failure.** A Backend failure inside a step is what it is today: a claim that failed is logged and the registration repeats
it as its state says; a result that could not be recorded is answered `retry`; a heartbeat that could not be carried out is
not answered. A step that panics, or a task that is cancelled, ends the Session with `INTERNAL` and the other steps in
flight are aborted with it (the `JoinSet` is dropped; the only end that aborts): invocations a claim took and no frame carried end with their leases,
a report not acknowledged is sent again by the Responder, which resumes elsewhere. A frame that cannot be written
(the Responder stopped reading) ends the Session in the same way, with no status. A Responder that stops sending (its
stream ends) is not read again, and the Session ends once every step in flight and every report or heartbeat waiting for
one was booked and its frames written, so a claim's invocations and a result's acknowledgement are never lost to a
half-closed stream; a stream that breaks ends the Session at once. The drain of the Session waits for
every step in flight, and for nothing else.

**Empty claims.** A claim begins when a queue wake names the registration, when the registration goes on from a
continuation, at a claim tick, and after a grant. A grant no longer makes a claim of its own: while a registration's
claim is in flight, the credits granted are added and one claim follows the one in flight, whatever the number of
grants that arrived meanwhile, and a grant that finds no claim in flight claims at once as before. A burst of grants
(each result frees a credit the Responder grants again) is therefore one claim, not one per grant. A claim is still
made when the watch of the registration's queues is open and the last one found nothing: the wake of [0220](0220-a-notification-wakes-one-registration-per-op-and-group-and-a-claim-that-took-something-wakes-the-next.md)
is what starts a claim for a call queued from now on, and the grant and the tick are the backstops for a call queued while
the registration had no credit. Dropping those claims on a watched registration would make a lost notification cost a call
a claim tick, and is left to the measurement of the next part (a row of `DEFERRED.md`).

**Time.** The conversation adds no wait on the `Clock` port and no timer of its own: a step ends when its Backend call
ends. The claim tick is the Session's one announced wait (`waits.claim`) and it is selected at every turn, whatever
is in flight: the loop registry marks a wait asleep from its first poll until the clock wakes it, so a tick
announced before a step began stays asleep while the step runs, exactly as it did around an inline step. Gating the
tick on "no step in flight" would starve the poll that makes a registration converge, the reopen of a queue watch
and the repeat of a claim whose answer is unknown for as long as results keep flowing. A tick that fires while steps
are in flight wants every registration; one with a claim in flight is claimed for again when that claim is booked.

**Ending.** A node drain, a token that ran out or did not validate, and a responder that stopped sending each put
the Session in the same state: it reads no frame, begins no claim and goes on from no continuation, and it finishes,
books and writes every step in flight (each is bounded by one Backend call) and every report or heartbeat already
read, and only then sends `GoAway`, closes `UNAUTHENTICATED` or ends. A claim the Backend applied is therefore
written before the Session ends, as it was when the loop ran a claim inline; one aborted with its answer unread
would leave attempts assigned to a Session that never told its responder of them. A stream that broke ends the
Session at once. A wake that cannot be acted on (a continuation while the Session ends or the responder drains) is
never offered to the loop again, so no arm of the loop re-arms itself without a change of state.

## Consequences

- A Session's Backend calls overlap: a result recording and a claim, or two recordings, are in flight together. One
  Responder's rate is then bounded by the Backend, which on Redis is what part 1 measured.
- The loop never awaits the Backend except for the inline steps above; the loop's own work is booking.
- A registration's credits are changed in the one place, so `capacity` and `credits` stay consistent: a grant during a
  claim in flight is added to the credits, and the claim books only what it took.
- The step tasks run on the runtime's workers, not in the loop's task, so their Backend calls can be in different threads.
- M3e adds stream steps keyed by the attempt without touching the loop's structure.

## The model of the stream frames (M3e builds it; nothing of it is code here)

A stream is an invocation with frames both ways, and the model so far (steps keyed by attempt) covers only what the
Responder sends. All of it:

- **Responder to node** (`SessionItem`, `SessionHalfClose`, a `Result` after them): steps keyed by the attempt, handled in
  the order read. Each item is one append to the stream channel; items of one stream waiting for an append are batched into
  the next append, so a stream is not capped at one item per Backend round trip. The append is the step's ask; booking
  it frees the credit the Responder is given back.
- **Node to Responder** (`SessionItem`, `SessionHalfClose`, `StreamEnd`): the node reads the stream's channel from the
  Backend, driven by the caller's appends (a notification, or the poll of the stream's state) and by the credits the
  Responder granted. A read is a step keyed by the attempt like any other, so reads of one stream never overlap. The
  frames it produces are written by the loop after the `Invocation` that opened the stream (the invocation is written when
  its claim is booked, and no read of the stream begins before), items in `seq` order, `SessionHalfClose` after the last
  item, and `StreamEnd` after the last frame of the stream, never before.
- **`SessionCredits`** changes the credits of one stream: the loop books it in the Session's state in one turn, as it
  books a grant, and wants the stream's read when a credit made one possible.
- **Bounds.** Parked and in-flight steps of streams count against their own bound (`STREAM_STEPS_IN_FLIGHT`), not
  against the 16 shared by results, claims and heartbeats, and a stream's parked frames are capped per stream: the
  Session is one HTTP/2 stream, so frames cannot be held back per stream by flow control: what bounds a stream is that
  its parked frames, at the cap, are not begun and the Session reads no further frame while they wait, which also holds
  back the frames of the others behind them. That head-of-line wait is bounded by the cap and by one Backend call per
  step, and is accepted; what is guaranteed is that a slow stream cannot fill the slots a result or a heartbeat needs. Results and heartbeats keep
  slots of their own for the same reason.
- **Ending.** A Session that ends writes the stream frames a step in flight produced as it writes any other, and
  `StreamEnd` of a stream the node loses is the node's reaper's to write, not this loop's.

The bounds named here are the rule; their values are M3e's to choose and measure.

## Alternatives considered

- **A mutex around the Session's registrations**, shared by the steps. The credits and the continuation of a claim are
  read, decided on and written across the Backend call, so each step would hold the lock across the await (a tokio mutex
  serialises the Session again) or release it and be wrong against a grant that arrived meanwhile.
- **An unbounded spawn per frame.** No backpressure: a Responder that reports faster than the Backend records fills the
  node's memory, and the transport's own flow control never engages.
- **One task per registration.** Splits the state by registration, but a Session's heartbeat, progress and token span
  registrations, and a result's attempt is found by its attempt, not its registration.
