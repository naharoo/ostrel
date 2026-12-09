# 0097. A transition says what it made, and a registration names its owner

- Status: Accepted. Amends [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md). Amended by [0102](0102-a-call-waits-for-a-responder-by-a-wait-entry-the-backend-expires-and-never-decides.md), [0172](0172-a-move-names-whose-call-it-was-so-that-metrics-are-counted-from-the-answer-of-a-transition.md)
- Date: 2026-12-05

## Context

[ADR 0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) measures calls by reading the call back after each transition, because the Backend port does not say what a transition did. A replayed result is counted again, a node that dies between the transition and the read counts nothing, and a call refused at admission has no series. The test `known_limitation_a_replayed_result_is_counted_again_because_the_port_does_not_say_it_was_a_replay` pins the over-count.

A registration records no owner either, so a resume that names another client's `reg_id` cannot be refused ([§18.2](../spec/18-responders.md)).

The layout rule (which layout version a node may start on, and the message "run ostrel migrate") already lives in `ostrel-backend` as `check_layout`, which the node calls for every Backend. No Redis-specific copy is left; only the migration target and the migration path, which are the Redis adapter's own.

## Decision

**The answer of a transition.** `admit`, `dispatch`, `complete`, `resolve` and `cancel` answer with what they made, in the same atomic step as the transition ([§19.3](../spec/19-backend-abstraction.md)):

- `Made::{New, Replay}`: this request made the change, or an earlier send of it had.
- `Moved { made, call: CallMove { left, entered, outcome }, attempts: Vec<AttemptMove { attempt, left, entered, outcome }> }`, with `AttemptPhase::{Running, Stopping, Ended}`.
- `Admission::{Admitted, Attached, Conflict}` carry `made`; `Transition::Applied`, `Completion::Accepted` and both `CancelResult` variants that change or report a call carry `moved`.
- A replay moves nothing: it names the state the call and its attempts are in on both sides, with the attempts the request concerned. This lets an adapter report it from the state alone, without storing the history of what the first send made.
- Only a request the Backend can recognise is a replay: `admit` by `call_id`, `complete` by attempt and exact result, and a `cancel` that finds its flag set or its call finished. A `dispatch` or `resolve` sent again finds its precondition gone and stays `Stale`, as before. Making them replays would need each to store the identity of its first send, for a count nobody takes from them: neither ends an attempt or a call by itself in a way a second send could be mistaken for. M2-1b's `Redeliver` and `RetryAt` may need it and will revisit this.
- Counting rule for M2-4: count a call or attempt outcome once, when the answer is `Made::New` and carries it. A node that dies between the transition and reading its answer still counts nothing; that is not fixable at the port, and a replay never counts twice.
- `wait`, `claim_invocations`, `progress` and `register` report no move. None of them ends an attempt or a call.

Redis scripts build the move from the state they already loaded (the call's state before, the call and attempts they changed, the outcomes they wrote), and return it with the tag. A transition never reads the call a second time, and a call completed with no retention, which Redis may delete within the same script, is reported from the script's own tables.

**A registration's owner.** `Registration` gains `client_id`, never empty (`Invalid`). `register` stores it, and `registrations` returns it. Re-binding a live `reg_id` as another client is a `Conflict` that changes nothing: the Backend refuses the takeover itself, so no caller can forget to. The refusal that tells a responder why (`RegisterRefused`) is core's, in M2-2; until then a foreign resume ends as a failed `register`. A registration whose lease has ended is absent and free to any client, as for any other redefinition.

**The stored shape.** The Redis registration hash gains a `client` field. It is backward compatible, so `LAYOUT_VERSION` stays `1` and no migration is written: nodes of the previous version ignore the field when they read the hash, and a new node reads a hash without it as owned by nobody. A registration that an older node wrote lists with an empty client and goes to the first client that re-binds it. Its lease is at most `lease_ttl`, so the window closes within a lease of the last old node leaving.

**The layout rule.** It is already in `ostrel-backend` with its tests; the row that listed it as still in the Redis adapter was stale and is deleted.

## Consequences

- The Backend answer types grow: `Transition`, `Completion` and `CancelResult` are larger than the unit variants they replace, and `Completion` is no longer `Copy`. The two enums whose size differs most (`Transition`, `Completion`) carry `#[expect(clippy::large_enum_variant)]` on the item: an answer is returned once and matched at once.
- The core, the node and the edge compile against the new answers and read none of the new fields. Metrics still read the call back; M2-4 changes that, replaces the `known_limitation_…` test by its opposite and gives `REJECTED` a series.
- An empty client id on a registration read back means "written before owners were recorded"; only the Redis adapter can produce it.
- M2-1b adds branches and retries: `Moved.attempts` is a list for that reason, and a collect decision may need a call-level field beside `outcome`.

## Alternatives considered

- **Keep reading the call back.** Rejected: it is the cause of the over-count and of the uncounted refusals.
- **A second reply value beside the answer, or an event stream of what happened.** Rejected: the answer already is the one atomic reply, and a stream is lossy by design ([§19.1](../spec/19-backend-abstraction.md) rule 7).
- **A boolean `replayed`.** Rejected by the code style: two states of one concept are an enum.
- **Bump the layout version and migrate for the owner field.** Rejected: nothing reads the field that cannot do without it, and a version bump forces `ostrel migrate` before every rollout for a field that old nodes ignore.
- **Leave the takeover check to the core.** Rejected: a Backend that accepts any client's `reg_id` hands every future caller of `register` the same hole to remember.
