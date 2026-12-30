-- The completion path: the rules of first-wins, attempt currency, stopping and pending outcomes that end an attempt,
-- a branch and a call. Every function here runs under the call row its entry function holds `FOR UPDATE`, and
-- writes the rows of the queues, attempts, entries and dedup records after it, in the order the ADR "Locks are
-- taken in one written order, and a claim never waits for a call row" gives: an invocation is deleted before its
-- Queue entry, as the claim that finds one stale does.
--
-- The call row does not order every writer of an attempt row: the heartbeat batch that only renews leases takes
-- attempt rows and no call row. So a function that decides an attempt's fate from what it reads (`resolve_call`,
-- `stop_one`, `supersede_live_attempts`) reads the attempt `FOR UPDATE`, which waits for such a batch and then
-- reads the lease and the node the batch left; `end_attempt_and_call` is only called with such a read made and
-- the row held. The writers of an attempt row are `start_attempt`, `supersede_live_attempts`, `stop_one`,
-- `end_attempt_and_call` and the batch, all but the batch under the call row; `purge_call` deletes the expiry
-- entries of its attempts before the attempts, which cannot meet a batch because a call that expires has no live
-- attempt and the batch locks live ones only. `complete_attempt` reads its attempt unlocked and decides only on
-- `accepted`, `ended_at` and `stop_since`, which a renewal never writes (it writes `session_id`, `node_id` and
-- `lease_expires_at`), so the rule does not reach it.

CREATE OR REPLACE FUNCTION {schema}.attempt_subject(p_call_id text, p_branch text, p_attempt integer) RETURNS text
LANGUAGE sql IMMUTABLE AS $$
    SELECT p_call_id || '|' || p_branch || '|' || p_attempt
$$;

CREATE OR REPLACE FUNCTION {schema}.plain_outcome(p_code text) RETURNS {schema}.outcome_t
LANGUAGE sql IMMUTABLE AS $$
    SELECT ROW(p_code, 'EXECUTED_UNSPECIFIED', 0, '\x'::bytea)::{schema}.outcome_t
$$;

CREATE OR REPLACE FUNCTION {schema}.schedule_expiry(p_kind text, p_subject text, p_due bigint) RETURNS void
LANGUAGE sql AS $$
    INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES (p_kind, p_subject, p_due)
    ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL
$$;

CREATE OR REPLACE FUNCTION {schema}.drop_attempt_entries(
    p_call_id text, p_branch text, p_attempt integer, p_kinds text[]
) RETURNS void
LANGUAGE sql AS $$
    DELETE FROM {schema}.expiry
    WHERE kind = ANY (p_kinds) AND subject = {schema}.attempt_subject(p_call_id, p_branch, p_attempt)
$$;

CREATE OR REPLACE FUNCTION {schema}.has_live_attempt(p_call_id text, p_branch text) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT FROM {schema}.attempts WHERE call_id = p_call_id AND branch = p_branch AND ended_at IS NULL
    )
$$;

-- The number of the last attempt dispatched for the branch: how many attempts it made.
CREATE OR REPLACE FUNCTION {schema}.attempts_made(p_call_id text, p_branch text) RETURNS integer
LANGUAGE sql STABLE AS $$
    SELECT coalesce(max(attempt), 0)::integer
    FROM {schema}.dispatched_attempts WHERE call_id = p_call_id AND branch = p_branch
$$;

-- Whether the call executed: yes when a responder's result won it; else unknown when one of the branch's
-- attempts may have run its handler, a live one included, and no when none did.
CREATE OR REPLACE FUNCTION {schema}.call_executed(p_call_id text, p_branch text, p_won boolean) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN p_won THEN 'YES'
        WHEN EXISTS (
            SELECT FROM {schema}.attempts a
            WHERE a.call_id = p_call_id AND a.branch = p_branch
              AND ((a.outcome).code IS NULL OR (a.outcome).executed IN ('YES', 'UNKNOWN'))
        ) THEN 'UNKNOWN'
        ELSE 'NO'
    END
$$;

-- `source` as the outcome of the branch: its code and details, and what only the Backend knows.
CREATE OR REPLACE FUNCTION {schema}.call_outcome(
    p_call_id text, p_branch text, p_source {schema}.outcome_t, p_won boolean
) RETURNS {schema}.outcome_t
LANGUAGE sql STABLE AS $$
    SELECT ROW((p_source).code, {schema}.call_executed(p_call_id, p_branch, p_won),
               {schema}.attempts_made(p_call_id, p_branch), (p_source).details)::{schema}.outcome_t
$$;

-- Moves the branch to a state; a call that is not a dispatched Broadcast is its one branch and moves with it.
CREATE OR REPLACE FUNCTION {schema}.set_branch_state(p_call_id text, p_branch text, p_state text) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE {schema}.call_branches SET state = p_state WHERE call_id = p_call_id AND branch = p_branch;
    UPDATE {schema}.calls SET state = p_state WHERE call_id = p_call_id AND collect IS NULL;
END
$$;

-- A Broadcast announces its own state where its branches settle.
CREATE OR REPLACE FUNCTION {schema}.announce_state(p_call_id text, p_state text) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT FROM {schema}.calls WHERE call_id = p_call_id AND collect IS NULL) THEN
        PERFORM {schema}.publish_call_changed(p_call_id, p_state);
    END IF;
END
$$;

-- Deletes the invocation the branch has queued, if any, with its queue expiry: its attempt ends at p_now with
-- p_ended as its outcome, nobody having claimed it.
CREATE OR REPLACE FUNCTION {schema}.dequeue(
    p_call_id text, p_branch text, p_ended {schema}.outcome_t, p_now bigint
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_inv record;
BEGIN
    DELETE FROM {schema}.invocations WHERE call_id = p_call_id AND branch = p_branch
    RETURNING grp, attempt INTO v_inv;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    UPDATE {schema}.dispatched_attempts
    SET unclaimed_at = p_now,
        unclaimed_outcome = ROW((p_ended).code, coalesce((p_ended).executed, 'EXECUTED_UNSPECIFIED'),
                                coalesce((p_ended).attempts, 0), coalesce((p_ended).details, '\x'::bytea))::{schema}.outcome_t,
        unclaimed_group = CASE WHEN v_inv.grp = '*' THEN NULL ELSE v_inv.grp END
    WHERE call_id = p_call_id AND branch = p_branch AND attempt = v_inv.attempt;
    DELETE FROM {schema}.expiry
    WHERE kind = 'Queue' AND subject = {schema}.attempt_subject(p_call_id, p_branch, v_inv.attempt);
    UPDATE {schema}.call_branches SET queued_group = NULL WHERE call_id = p_call_id AND branch = p_branch;
END
$$;

-- Removes the entry that makes the branch's next attempt due: the branch no longer backs off.
CREATE OR REPLACE FUNCTION {schema}.cancel_retry(p_call_id text, p_branch text) RETURNS void
LANGUAGE sql AS $$
    DELETE FROM {schema}.expiry WHERE kind = 'RetryDue' AND subject = p_call_id || '|' || p_branch
$$;

-- Ends every attempt still live once another attempt won, and tells each one's node to cancel it.
CREATE OR REPLACE FUNCTION {schema}.supersede_live_attempts(p_call_id text, p_branch text, p_now bigint) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_attempt record;
BEGIN
    FOR v_attempt IN
        SELECT attempt, node_id FROM {schema}.attempts
        WHERE call_id = p_call_id AND branch = p_branch AND ended_at IS NULL ORDER BY attempt FOR UPDATE
    LOOP
        UPDATE {schema}.attempts
        SET outcome = ROW('CANCELLED', 'UNKNOWN', 0, '\x'::bytea)::{schema}.outcome_t, ended_at = p_now
        WHERE call_id = p_call_id AND branch = p_branch AND attempt = v_attempt.attempt;
        PERFORM {schema}.drop_attempt_entries(p_call_id, p_branch, v_attempt.attempt,
            ARRAY['AttemptLease', 'AttemptTimeout', 'Progress', 'StopGrace']);
        PERFORM {schema}.publish_cancel_attempt(v_attempt.node_id, p_call_id, p_branch, v_attempt.attempt, 'SUPERSEDED');
    END LOOP;
END
$$;

-- What the end of a call does to the Dedup Record it owns: a result that won with an OK or a declared error
-- completes the record, cached when its size is within the limit; any other end releases it. Answers when a
-- completed record expires, or none. The record is written by its row lock alone: the advisory lock of its name
-- belongs to the admissions, which come before a call row in the lock order.
CREATE OR REPLACE FUNCTION {schema}.settle_dedup(
    p_call_id text, p_outcome {schema}.outcome_t, p_completes boolean, p_now bigint, p_size bigint
) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_call {schema}.calls%ROWTYPE;
    v_expires bigint;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls WHERE call_id = p_call_id;
    PERFORM 1 FROM {schema}.dedup_records d
    WHERE d.name = v_call.dedup AND d.call_id = p_call_id AND d.state = 'IN_FLIGHT' FOR UPDATE;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;
    IF NOT (p_completes AND (p_outcome).code IN ('OK', 'APP_ERROR', 'INCOMPLETE')) THEN
        DELETE FROM {schema}.dedup_records WHERE name = v_call.dedup;
        RETURN NULL;
    END IF;
    v_expires := greatest(coalesce({schema}.lease_end(v_call.admitted_at, v_call.dedup_window), p_now), p_now);
    UPDATE {schema}.dedup_records
    SET state = 'COMPLETED', cached = p_size <= v_call.max_cached, expires_at = v_expires
    WHERE name = v_call.dedup;
    RETURN v_expires;
END
$$;

-- Ends the call with an outcome, keeping its result: the response of a winning OK, else nothing. The call and its
-- result expire once kept for the call's result retention, and no sooner than the Dedup Record it completes;
-- never, if that is beyond the times held exactly. It drops the entries about the call itself.
CREATE OR REPLACE FUNCTION {schema}.finish_call(
    p_call_id text, p_outcome {schema}.outcome_t, p_completes boolean, p_now bigint, p_payload bytea, p_size bigint
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_call {schema}.calls%ROWTYPE;
    v_expires bigint;
    v_kept bigint;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls WHERE call_id = p_call_id;
    IF v_call.dedup IS NOT NULL THEN
        v_kept := {schema}.settle_dedup(p_call_id, p_outcome, p_completes, p_now, coalesce(p_size, 0));
    END IF;
    v_expires := {schema}.lease_end(p_now, v_call.result_retention);
    IF v_kept IS NOT NULL AND v_expires IS NOT NULL THEN
        v_expires := greatest(v_expires, v_kept);
    END IF;
    UPDATE {schema}.calls
    SET state = 'COMPLETED', outcome = p_outcome, forwarded_token = NULL, result = coalesce(p_payload, '\x'::bytea),
        result_size = coalesce(p_size, 0), completed_at = p_now, expires_at = v_expires
    WHERE call_id = p_call_id;
    DELETE FROM {schema}.expiry
    WHERE kind IN ('Dispatch', 'Wait', 'CallDeadline', 'StreamIdle') AND subject = p_call_id;
    PERFORM {schema}.publish_call_changed(p_call_id, 'COMPLETED');
END
$$;

-- Ends the branch with `source` as its outcome, deleting its queued invocation and its retry entry. A winning
-- result ends the attempts still live. A Broadcast's branch keeps the response of its winning result and what it
-- counts against the cache limit. Answers the branch's outcome.
CREATE OR REPLACE FUNCTION {schema}.complete_branch(
    p_call_id text, p_branch text, p_source {schema}.outcome_t, p_won boolean, p_now bigint, p_payload bytea,
    p_size bigint
) RETURNS {schema}.outcome_t
LANGUAGE plpgsql AS $$
DECLARE
    v_outcome {schema}.outcome_t;
    v_dispatched boolean;
BEGIN
    IF p_won THEN
        PERFORM {schema}.supersede_live_attempts(p_call_id, p_branch, p_now);
    END IF;
    v_outcome := {schema}.call_outcome(p_call_id, p_branch, p_source, p_won);
    PERFORM {schema}.dequeue(p_call_id, p_branch,
        CASE WHEN p_won THEN ROW('CANCELLED', 'NO', 0, '\x'::bytea)::{schema}.outcome_t ELSE v_outcome END, p_now);
    PERFORM {schema}.cancel_retry(p_call_id, p_branch);
    SELECT collect IS NOT NULL INTO v_dispatched FROM {schema}.calls WHERE call_id = p_call_id;
    UPDATE {schema}.call_branches
    SET state = 'COMPLETED', outcome = v_outcome, pending = NULL, pending_kind = NULL,
        payload = CASE WHEN v_dispatched THEN coalesce(p_payload, '\x'::bytea) ELSE payload END,
        size = CASE WHEN v_dispatched THEN coalesce(p_size, 0) ELSE size END
    WHERE call_id = p_call_id AND branch = p_branch;
    RETURN v_outcome;
END
$$;

-- Ends the call, which is its one branch.
CREATE OR REPLACE FUNCTION {schema}.complete_call(
    p_call_id text, p_branch text, p_source {schema}.outcome_t, p_won boolean, p_now bigint, p_payload bytea,
    p_size bigint
) RETURNS {schema}.outcome_t
LANGUAGE plpgsql AS $$
DECLARE
    v_outcome {schema}.outcome_t;
BEGIN
    v_outcome := {schema}.complete_branch(p_call_id, p_branch, p_source, p_won, p_now, p_payload, p_size);
    PERFORM {schema}.finish_call(p_call_id, v_outcome, p_won OR (v_outcome).code = 'INCOMPLETE', p_now, p_payload,
        p_size);
    RETURN v_outcome;
END
$$;

-- Ends the branch of the call: a call that is not a dispatched Broadcast ends with its one branch.
CREATE OR REPLACE FUNCTION {schema}.ends_branch(
    p_call_id text, p_branch text, p_source {schema}.outcome_t, p_won boolean, p_now bigint, p_payload bytea,
    p_size bigint
) RETURNS {schema}.outcome_t
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT FROM {schema}.calls WHERE call_id = p_call_id AND collect IS NOT NULL) THEN
        RETURN {schema}.complete_branch(p_call_id, p_branch, p_source, p_won, p_now, p_payload, p_size);
    END IF;
    RETURN {schema}.complete_call(p_call_id, p_branch, p_source, p_won, p_now, p_payload, p_size);
END
$$;

-- The first pending outcome wins: the source becomes the pending outcome only if there is none. One set by an
-- attempt or progress timeout yields to an explicit cancel; one that is the end of another attempt, a declared
-- error apart, which a responder produced, yields to the call deadline.
CREATE OR REPLACE FUNCTION {schema}.offer_pending(
    p_call_id text, p_branch text, p_source {schema}.outcome_t, p_yields_to_cancel boolean, p_ends_another boolean
) RETURNS void
LANGUAGE sql AS $$
    UPDATE {schema}.call_branches
    SET pending = {schema}.call_outcome(p_call_id, p_branch, p_source, false),
        pending_kind = CASE
            WHEN p_yields_to_cancel THEN 'yields_to_cancel'
            WHEN p_ends_another AND (p_source).code <> 'APP_ERROR' THEN 'ends_another_attempt'
            ELSE 'firm'
        END
    WHERE call_id = p_call_id AND branch = p_branch AND (pending).code IS NULL
$$;

-- A pending outcome the call deadline replaces becomes the DEADLINE_EXCEEDED the deadline decides, at the call
-- deadline, whether or not the deadline was applied yet.
CREATE OR REPLACE FUNCTION {schema}.end_yielding_at_deadline(p_call_id text, p_branch text, p_now bigint) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (
        SELECT FROM {schema}.call_branches b JOIN {schema}.calls c ON c.call_id = b.call_id
        WHERE b.call_id = p_call_id AND b.branch = p_branch
          AND b.pending_kind IN ('yields_to_cancel', 'ends_another_attempt') AND p_now >= c.deadline
    ) THEN
        UPDATE {schema}.call_branches SET pending = NULL, pending_kind = NULL
        WHERE call_id = p_call_id AND branch = p_branch;
        PERFORM {schema}.offer_pending(p_call_id, p_branch, {schema}.plain_outcome('DEADLINE_EXCEEDED'), false, false);
    END IF;
END
$$;

-- What a cancel offers as the pending outcome of a branch with a live attempt: a pending outcome a timer set
-- yields to it, unless the call deadline has come, which makes it the DEADLINE_EXCEEDED the deadline decides.
CREATE OR REPLACE FUNCTION {schema}.yield_to_cancel(p_call_id text, p_branch text, p_now bigint) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM {schema}.end_yielding_at_deadline(p_call_id, p_branch, p_now);
    UPDATE {schema}.call_branches SET pending = NULL, pending_kind = NULL
    WHERE call_id = p_call_id AND branch = p_branch AND pending_kind = 'yields_to_cancel';
END
$$;

-- Marks the live attempt stopping for a reason, or gives it the later reason if it is stopping already, and tells
-- its node to cancel it.
CREATE OR REPLACE FUNCTION {schema}.stop_one(
    p_call_id text, p_branch text, p_attempt integer, p_reason text, p_now bigint
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_attempt {schema}.attempts%ROWTYPE;
    v_due bigint;
BEGIN
    SELECT * INTO v_attempt FROM {schema}.attempts
    WHERE call_id = p_call_id AND branch = p_branch AND attempt = p_attempt FOR UPDATE;
    IF v_attempt.stop_since IS NOT NULL THEN
        UPDATE {schema}.attempts SET stop_reason = p_reason
        WHERE call_id = p_call_id AND branch = p_branch AND attempt = p_attempt;
    ELSE
        UPDATE {schema}.attempts SET stop_reason = p_reason, stop_since = p_now
        WHERE call_id = p_call_id AND branch = p_branch AND attempt = p_attempt;
        PERFORM {schema}.drop_attempt_entries(p_call_id, p_branch, p_attempt, ARRAY['AttemptTimeout', 'Progress']);
        SELECT {schema}.lease_end(p_now, c.stop_grace) INTO v_due FROM {schema}.calls c WHERE c.call_id = p_call_id;
        IF v_due IS NOT NULL THEN
            PERFORM {schema}.schedule_expiry('StopGrace', {schema}.attempt_subject(p_call_id, p_branch, p_attempt),
                v_due);
        END IF;
    END IF;
    PERFORM {schema}.publish_cancel_attempt(v_attempt.node_id, p_call_id, p_branch, p_attempt, p_reason);
END
$$;

-- Marks every live attempt stopping for a reason, or gives one already stopping the later reason while it keeps
-- its start. The branch runs on, so its queued invocation and its retry are gone.
CREATE OR REPLACE FUNCTION {schema}.stop_live_attempts(
    p_call_id text, p_branch text, p_reason text, p_now bigint
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_attempt integer;
BEGIN
    PERFORM {schema}.dequeue(p_call_id, p_branch, ROW('CANCELLED', 'NO', 0, '\x'::bytea)::{schema}.outcome_t, p_now);
    PERFORM {schema}.cancel_retry(p_call_id, p_branch);
    PERFORM {schema}.set_branch_state(p_call_id, p_branch, 'RUNNING');
    FOR v_attempt IN
        SELECT attempt FROM {schema}.attempts
        WHERE call_id = p_call_id AND branch = p_branch AND ended_at IS NULL ORDER BY attempt
    LOOP
        PERFORM {schema}.stop_one(p_call_id, p_branch, v_attempt, p_reason, p_now);
    END LOOP;
    PERFORM {schema}.announce_state(p_call_id, 'RUNNING');
END
$$;

-- Sends the branch to BACKOFF with its next attempt due at p_at: the attempt that ended, or never started, is
-- followed by the next number. `retried_after` is the outcome of that attempt.
CREATE OR REPLACE FUNCTION {schema}.back_off(
    p_call_id text, p_branch text, p_at bigint, p_retried_after {schema}.outcome_t, p_now bigint
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_following integer;
BEGIN
    UPDATE {schema}.call_branches
    SET current_attempt = current_attempt + 1, retries = retries + 1, retry_due = p_at,
        retry_attempts = retry_attempts || (current_attempt + 1),
        retry_scheduled = retry_scheduled || p_now, retry_due_at = retry_due_at || p_at
    WHERE call_id = p_call_id AND branch = p_branch
    RETURNING current_attempt INTO v_following;
    UPDATE {schema}.call_branches
    SET led = ROW('retry', ROW((p_retried_after).code, coalesce((p_retried_after).executed, 'EXECUTED_UNSPECIFIED'),
                               coalesce((p_retried_after).attempts, 0), coalesce((p_retried_after).details, '\x'::bytea))
                  ::{schema}.outcome_t, v_following, p_at, NULL)::{schema}.led_t
    WHERE call_id = p_call_id AND branch = p_branch;
    PERFORM {schema}.set_branch_state(p_call_id, p_branch, 'BACKOFF');
    DELETE FROM {schema}.expiry WHERE kind IN ('Dispatch', 'Wait') AND subject = p_call_id;
    PERFORM {schema}.schedule_expiry('RetryDue', p_call_id || '|' || p_branch, p_at);
    PERFORM {schema}.announce_state(p_call_id, 'BACKOFF');
END
$$;

-- Queues the next attempt of the branch at once in a group until the queue expiry.
CREATE OR REPLACE FUNCTION {schema}.redeliver(
    p_call_id text, p_branch text, p_group text, p_queue_expires_at bigint, p_now bigint, p_span text
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_call {schema}.calls%ROWTYPE;
    v_attempt integer;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls WHERE call_id = p_call_id;
    UPDATE {schema}.call_branches
    SET redeliveries = redeliveries + 1, led = ROW('redelivery', NULL, NULL, NULL, p_group)::{schema}.led_t
    WHERE call_id = p_call_id AND branch = p_branch
    RETURNING current_attempt + 1 INTO v_attempt;
    PERFORM {schema}.enqueue_invocation(v_call, p_branch, p_group, v_attempt, p_queue_expires_at, p_now, NULL, NULL,
        p_span, v_call.prefer_labels, v_call.prefer_wait);
    PERFORM {schema}.set_branch_state(p_call_id, p_branch, 'QUEUED');
    PERFORM {schema}.announce_state(p_call_id, 'QUEUED');
END
$$;

-- Ends the branch with `source` as the outcome of its attempt that has no claim: at once if no attempt is live,
-- else as its pending outcome while its live attempts stop.
CREATE OR REPLACE FUNCTION {schema}.end_call_by(
    p_call_id text, p_branch text, p_source {schema}.outcome_t, p_now bigint
) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF {schema}.has_live_attempt(p_call_id, p_branch) THEN
        PERFORM {schema}.offer_pending(p_call_id, p_branch, p_source, false, true);
        PERFORM {schema}.stop_live_attempts(p_call_id, p_branch, (p_source).code, p_now);
    ELSE
        PERFORM {schema}.ends_branch(p_call_id, p_branch, p_source, false, p_now, NULL, NULL);
    END IF;
END
$$;

-- Ends a live attempt and applies what its end does to its branch, current attempt or not: a winning result ends
-- the branch; a pending outcome becomes final once no attempt is live; an attempt that is no longer current ends
-- only itself; the end of the current attempt follows the continuation, with the source as the outcome it ends the
-- branch with.
CREATE OR REPLACE FUNCTION {schema}.end_attempt_and_call(
    p_call_id text, p_branch text, p_attempt integer, p_ended {schema}.outcome_t, p_source {schema}.outcome_t,
    p_won boolean, p_now bigint, p_payload bytea, p_size bigint, p_upon text, p_at bigint, p_span text
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_branch {schema}.call_branches%ROWTYPE;
    v_group text;
BEGIN
    UPDATE {schema}.attempts SET outcome = p_ended, ended_at = p_now
    WHERE call_id = p_call_id AND branch = p_branch AND attempt = p_attempt
    RETURNING grp INTO v_group;
    PERFORM {schema}.drop_attempt_entries(p_call_id, p_branch, p_attempt,
        ARRAY['AttemptLease', 'AttemptTimeout', 'Progress', 'StopGrace']);
    IF p_won THEN
        PERFORM {schema}.ends_branch(p_call_id, p_branch, p_source, true, p_now, p_payload, p_size);
        RETURN;
    END IF;
    PERFORM {schema}.end_yielding_at_deadline(p_call_id, p_branch, p_now);
    SELECT * INTO v_branch FROM {schema}.call_branches WHERE call_id = p_call_id AND branch = p_branch;
    IF (v_branch.pending).code IS NOT NULL THEN
        IF NOT {schema}.has_live_attempt(p_call_id, p_branch) THEN
            PERFORM {schema}.ends_branch(p_call_id, p_branch, v_branch.pending, false, p_now, NULL, NULL);
        END IF;
        RETURN;
    END IF;
    IF p_attempt <> v_branch.current_attempt THEN
        RETURN;
    END IF;
    IF p_upon = 'retry' THEN
        PERFORM {schema}.back_off(p_call_id, p_branch, p_at, p_ended, p_now);
    ELSIF p_upon = 'redeliver' THEN
        UPDATE {schema}.attempts SET redelivered = true
        WHERE call_id = p_call_id AND branch = p_branch AND attempt = p_attempt;
        PERFORM {schema}.redeliver(p_call_id, p_branch, v_group, p_at, p_now, p_span);
    ELSE
        PERFORM {schema}.end_call_by(p_call_id, p_branch, p_source, p_now);
    END IF;
END
$$;

-- The phase of an attempt: ended, stopping or running.
CREATE OR REPLACE FUNCTION {schema}.phase_of(p_ended bigint, p_since bigint) RETURNS text
LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE WHEN p_ended IS NOT NULL THEN 'ENDED' WHEN p_since IS NOT NULL THEN 'STOPPING' ELSE 'RUNNING' END
$$;

-- What a step compares its end with: the state of the call and the phase of each attempt claimed so far.
CREATE OR REPLACE FUNCTION {schema}.observe(p_call_id text) RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object(
        'state', (SELECT c.state FROM {schema}.calls c WHERE c.call_id = p_call_id),
        'phases', coalesce((
            SELECT jsonb_object_agg(a.branch || '|' || a.attempt, {schema}.phase_of(a.ended_at, a.stop_since))
            FROM {schema}.attempts a WHERE a.call_id = p_call_id), '{}'::jsonb))
$$;

-- The row that stands for the call in the answer of a step: the call as the step left it, entered from p_left.
CREATE OR REPLACE FUNCTION {schema}.call_move(
    p_tag text, p_made text, p_call_id text, p_left text, p_led {schema}.led_t, p_final boolean
) RETURNS {schema}.moved_t
LANGUAGE plpgsql STABLE AS $$
DECLARE
    v {schema}.moved_t;
    c {schema}.calls%ROWTYPE;
BEGIN
    SELECT * INTO c FROM {schema}.calls WHERE call_id = p_call_id;
    v.tag := p_tag;
    v.made := p_made;
    v.call_id := p_call_id;
    v.left_state := p_left;
    v.entered_state := c.state;
    v.op := c.op;
    v.pattern := c.exchange_pattern;
    v.admitted_at := c.admitted_at;
    v.sampled := c.sampled;
    v.trace_id := c.trace_id;
    v.out_code := (c.outcome).code;
    v.out_executed := (c.outcome).executed;
    v.out_attempts := (c.outcome).attempts;
    v.out_details := (c.outcome).details;
    v.led_kind := (p_led).kind;
    v.led_code := ((p_led).outcome).code;
    v.led_executed := ((p_led).outcome).executed;
    v.led_attempts := ((p_led).outcome).attempts;
    v.led_details := ((p_led).outcome).details;
    v.led_attempt := (p_led).attempt;
    v.led_at := (p_led).at;
    v.led_group := (p_led).grp;
    v.is_final := p_final;
    RETURN v;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.attempt_row(
    p_op text, p_attempt {schema}.attempts, p_left text, p_entered text
) RETURNS {schema}.moved_t
LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE
    v {schema}.moved_t;
BEGIN
    v.tag := 'attempt';
    v.op := p_op;
    v.branch := p_attempt.branch;
    v.attempt := p_attempt.attempt;
    v.grp := p_attempt.grp;
    v.phase_left := p_left;
    v.phase_entered := p_entered;
    IF p_entered = 'ENDED' THEN
        v.a_code := (p_attempt.outcome).code;
        v.a_executed := (p_attempt.outcome).executed;
        v.a_attempts := (p_attempt.outcome).attempts;
        v.a_details := (p_attempt.outcome).details;
    END IF;
    RETURN v;
END
$$;

-- The attempts whose phase differs from the one `p_before` observed, in the order of the branches and of the attempts.
CREATE OR REPLACE FUNCTION {schema}.attempt_moves(p_call_id text, p_before jsonb) RETURNS SETOF {schema}.moved_t
LANGUAGE plpgsql STABLE AS $$
DECLARE
    v_op text;
    v_attempt {schema}.attempts%ROWTYPE;
    v_left text;
    v_entered text;
BEGIN
    SELECT op INTO v_op FROM {schema}.calls WHERE call_id = p_call_id;
    FOR v_attempt IN
        SELECT a.* FROM {schema}.attempts a
        LEFT JOIN {schema}.call_branches b ON b.call_id = a.call_id AND b.branch = a.branch
        WHERE a.call_id = p_call_id ORDER BY coalesce(b.position, 0), a.branch, a.attempt
    LOOP
        v_left := p_before -> 'phases' ->> (v_attempt.branch || '|' || v_attempt.attempt);
        v_entered := {schema}.phase_of(v_attempt.ended_at, v_attempt.stop_since);
        IF v_left IS NOT NULL AND v_left <> v_entered THEN
            RETURN NEXT {schema}.attempt_row(v_op, v_attempt, v_left, v_entered);
        END IF;
    END LOOP;
END
$$;

-- The attempts in the phase they are in, which a replay answers with: one attempt, or every live one of the
-- branch when p_attempt is null.
CREATE OR REPLACE FUNCTION {schema}.attempt_standing(p_call_id text, p_branch text, p_attempt integer)
RETURNS SETOF {schema}.moved_t
LANGUAGE plpgsql STABLE AS $$
DECLARE
    v_op text;
    v_attempt {schema}.attempts%ROWTYPE;
    v_phase text;
BEGIN
    SELECT op INTO v_op FROM {schema}.calls WHERE call_id = p_call_id;
    FOR v_attempt IN
        SELECT * FROM {schema}.attempts a
        WHERE a.call_id = p_call_id AND a.branch = p_branch
          AND (a.attempt = p_attempt OR (p_attempt IS NULL AND a.ended_at IS NULL))
        ORDER BY a.attempt
    LOOP
        v_phase := {schema}.phase_of(v_attempt.ended_at, v_attempt.stop_since);
        RETURN NEXT {schema}.attempt_row(v_op, v_attempt, v_phase, v_phase);
    END LOOP;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.broadcast_branches(p_call_id text) RETURNS SETOF {schema}.call_branches
LANGUAGE sql STABLE AS $$
    SELECT * FROM {schema}.call_branches WHERE call_id = p_call_id AND branch <> '' ORDER BY position
$$;

-- What a Collect Policy decides from the branches so far: OK or INCOMPLETE, or nothing yet.
CREATE OR REPLACE FUNCTION {schema}.decision(p_collect text, p_call_id text) RETURNS text
LANGUAGE plpgsql STABLE AS $$
DECLARE
    v_total integer;
    v_terminal integer;
    v_ok integer;
    v_votes integer;
BEGIN
    SELECT count(*), count(*) FILTER (WHERE state = 'COMPLETED'),
           count(*) FILTER (WHERE state = 'COMPLETED' AND (outcome).code = 'OK')
    INTO v_total, v_terminal, v_ok FROM {schema}.call_branches WHERE call_id = p_call_id AND branch <> '';
    IF p_collect = 'ALL' THEN
        IF v_terminal = v_total THEN
            RETURN CASE WHEN v_ok = v_total THEN 'OK' ELSE 'INCOMPLETE' END;
        END IF;
    ELSIF p_collect = 'FIRST_OK' THEN
        IF v_ok >= 1 THEN
            RETURN 'OK';
        END IF;
        IF v_terminal = v_total THEN
            RETURN 'INCOMPLETE';
        END IF;
    ELSE
        v_votes := substr(p_collect, 8)::integer;
        IF v_ok >= v_votes THEN
            RETURN 'OK';
        END IF;
        IF v_ok + (v_total - v_terminal) < v_votes THEN
            RETURN 'INCOMPLETE';
        END IF;
    END IF;
    RETURN NULL;
END
$$;

-- Ends a branch the Collect Policy no longer needs: CANCELLED at once if no attempt is live, else once they stop.
CREATE OR REPLACE FUNCTION {schema}.stop_for_collect(p_call_id text, p_branch text, p_now bigint) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_source {schema}.outcome_t := ROW('CANCELLED', NULL, NULL,
        '\x3211'::bytea || convert_to('COLLECT_SATISFIED', 'UTF8'))::{schema}.outcome_t;
BEGIN
    IF EXISTS (SELECT FROM {schema}.call_branches WHERE call_id = p_call_id AND branch = p_branch AND state = 'COMPLETED')
    THEN
        RETURN;
    END IF;
    IF {schema}.has_live_attempt(p_call_id, p_branch) THEN
        PERFORM {schema}.offer_pending(p_call_id, p_branch, v_source, false, false);
        PERFORM {schema}.stop_live_attempts(p_call_id, p_branch, 'COLLECT_SATISFIED', p_now);
    ELSE
        PERFORM {schema}.complete_branch(p_call_id, p_branch, v_source, false, p_now, NULL, NULL);
    END IF;
END
$$;

-- Fixes what the branches ended with, as the Broadcast's outcome: the code, whether any branch executed and how many
-- attempts they made between them.
CREATE OR REPLACE FUNCTION {schema}.decide(p_call_id text, p_code text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_branch {schema}.call_branches%ROWTYPE;
    v_outcome {schema}.outcome_t;
    v_attempts bigint := 0;
    v_size bigint := 0;
    v_executed text := 'NO';
BEGIN
    FOR v_branch IN SELECT * FROM {schema}.broadcast_branches(p_call_id) LOOP
        v_outcome := CASE
            WHEN (v_branch.outcome).code IS NOT NULL THEN v_branch.outcome
            WHEN (v_branch.pending).code IS NOT NULL THEN v_branch.pending
            ELSE ROW('UNSPECIFIED', 'UNKNOWN', 0, '\x'::bytea)::{schema}.outcome_t END;
        UPDATE {schema}.call_branches SET decided = v_outcome, decided_payload = coalesce(payload, '\x'::bytea)
        WHERE call_id = p_call_id AND branch = v_branch.branch;
        v_attempts := v_attempts + coalesce((v_outcome).attempts, 0);
        v_size := v_size + coalesce(v_branch.size, 0);
        IF (v_outcome).executed = 'YES' THEN
            v_executed := 'YES';
        ELSIF (v_outcome).executed = 'UNKNOWN' AND v_executed = 'NO' THEN
            v_executed := 'UNKNOWN';
        END IF;
    END LOOP;
    UPDATE {schema}.calls
    SET decided = ROW(p_code, v_executed, v_attempts, '\x'::bytea)::{schema}.outcome_t, decided_size = v_size
    WHERE call_id = p_call_id;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.derived_state(p_call_id text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN bool_and(state = 'COMPLETED') THEN 'COMPLETED'
        WHEN bool_or(state = 'RUNNING') THEN 'RUNNING'
        WHEN bool_or(state = 'QUEUED') THEN 'QUEUED'
        ELSE 'BACKOFF' END
    FROM {schema}.call_branches WHERE call_id = p_call_id AND branch <> ''
$$;

CREATE OR REPLACE FUNCTION {schema}.completed_branches(p_call_id text) RETURNS integer
LANGUAGE sql STABLE AS $$
    SELECT count(*)::integer FROM {schema}.call_branches
    WHERE call_id = p_call_id AND branch <> '' AND state = 'COMPLETED'
$$;

-- Settles the Broadcast after a step touched its branches: the Collect Policy decides once it can, the branches
-- it no longer needs stop, and the call completes with its last branch.
CREATE OR REPLACE FUNCTION {schema}.settle_broadcast(
    p_call_id text, p_before_state text, p_before_ended integer, p_now bigint, p_force text DEFAULT NULL
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_call {schema}.calls%ROWTYPE;
    v_code text;
    v_branch text;
    v_decided_now boolean := false;
    v_state text;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls WHERE call_id = p_call_id;
    IF (v_call.decided).code IS NULL AND p_force IS NOT NULL THEN
        PERFORM {schema}.decide(p_call_id, p_force);
        v_decided_now := true;
    ELSIF (v_call.decided).code IS NULL THEN
        v_code := {schema}.decision(v_call.collect, p_call_id);
        IF v_code IS NOT NULL THEN
            FOR v_branch IN SELECT branch FROM {schema}.broadcast_branches(p_call_id) LOOP
                PERFORM {schema}.stop_for_collect(p_call_id, v_branch, p_now);
            END LOOP;
            PERFORM {schema}.decide(p_call_id, v_code);
            v_decided_now := true;
        END IF;
    END IF;
    v_state := {schema}.derived_state(p_call_id);
    IF v_state = 'COMPLETED' THEN
        IF (SELECT (decided).code FROM {schema}.calls WHERE call_id = p_call_id) IS NULL THEN
            PERFORM {schema}.decide(p_call_id, 'INCOMPLETE');
        END IF;
        SELECT * INTO v_call FROM {schema}.calls WHERE call_id = p_call_id;
        PERFORM {schema}.finish_call(p_call_id, v_call.decided,
            (v_call.decided).code IN ('OK', 'INCOMPLETE'), p_now, '\x'::bytea, v_call.decided_size);
    ELSIF v_state <> p_before_state OR {schema}.completed_branches(p_call_id) > p_before_ended OR v_decided_now THEN
        UPDATE {schema}.calls SET state = v_state WHERE call_id = p_call_id;
        PERFORM {schema}.publish_call_changed(p_call_id, v_state);
    END IF;
END
$$;

-- A row of the answer of a step that moved nothing: the tag says why, the detail says what an invalid step did wrong.
CREATE OR REPLACE FUNCTION {schema}.non_move(p_tag text, p_detail text DEFAULT NULL) RETURNS {schema}.moved_t
LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE
    v {schema}.moved_t;
BEGIN
    v.tag := p_tag;
    v.detail := p_detail;
    RETURN v;
END
$$;

-- The answer of a step that applied: the call as it stands, then the attempts that changed phase. A Broadcast
-- settles first, as the step may have decided its Collect Policy.
CREATE OR REPLACE FUNCTION {schema}.step_rows(
    p_tag text, p_call_id text, p_branch text, p_before jsonb, p_before_ended integer, p_now bigint,
    p_final boolean, p_force text DEFAULT NULL
) RETURNS SETOF {schema}.moved_t
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT FROM {schema}.calls WHERE call_id = p_call_id AND collect IS NOT NULL) THEN
        PERFORM {schema}.settle_broadcast(p_call_id, p_before ->> 'state', p_before_ended, p_now, p_force);
    END IF;
    RETURN NEXT {schema}.call_move(p_tag, 'new', p_call_id, p_before ->> 'state',
        (SELECT b.led FROM {schema}.call_branches b WHERE b.call_id = p_call_id AND b.branch = p_branch), p_final);
    RETURN QUERY SELECT * FROM {schema}.attempt_moves(p_call_id, p_before);
END
$$;

CREATE OR REPLACE FUNCTION {schema}.complete_attempt(
    p_call_id text, p_branch text, p_attempt integer, p_identity bytea, p_wins boolean,
    p_run_code text, p_run_executed text, p_run_details bytea,
    p_stop_code text, p_stop_executed text, p_stop_details bytea,
    p_payload bytea, p_size bigint, p_upon text, p_at bigint, p_span text
) RETURNS SETOF {schema}.moved_t
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_call {schema}.calls%ROWTYPE;
    v_attempt {schema}.attempts%ROWTYPE;
    v_branch {schema}.call_branches%ROWTYPE;
    v_identity bytea := decode(md5(p_identity), 'hex');
    v_ended {schema}.outcome_t;
    v_before jsonb;
    v_before_ended integer;
    v_final boolean;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > v_now) FOR UPDATE;
    IF NOT FOUND THEN
        RETURN NEXT {schema}.non_move('gone');
        RETURN;
    END IF;
    SELECT * INTO v_attempt FROM {schema}.attempts
    WHERE call_id = p_call_id AND branch = p_branch AND attempt = p_attempt;
    IF NOT FOUND THEN
        RETURN NEXT {schema}.non_move('gone');
        RETURN;
    END IF;
    IF v_attempt.accepted = v_identity THEN
        RETURN NEXT {schema}.call_move('accepted', 'replay', p_call_id, v_call.state, v_attempt.accepted_led,
            v_attempt.accepted_final);
        RETURN QUERY SELECT * FROM {schema}.attempt_standing(p_call_id, p_branch, p_attempt);
        RETURN;
    END IF;
    SELECT * INTO v_branch FROM {schema}.call_branches WHERE call_id = p_call_id AND branch = p_branch;
    IF (v_branch.outcome).code IS NOT NULL THEN
        RETURN NEXT {schema}.non_move('already_completed');
        RETURN;
    END IF;
    IF v_attempt.ended_at IS NOT NULL THEN
        RETURN NEXT {schema}.non_move('gone');
        RETURN;
    END IF;
    v_ended := CASE WHEN v_attempt.stop_since IS NOT NULL
        THEN ROW(p_stop_code, p_stop_executed, NULL, p_stop_details)::{schema}.outcome_t
        ELSE ROW(p_run_code, p_run_executed, NULL, p_run_details)::{schema}.outcome_t END;
    v_before := {schema}.observe(p_call_id);
    v_before_ended := {schema}.completed_branches(p_call_id);
    UPDATE {schema}.call_branches SET led = NULL WHERE call_id = p_call_id AND branch = p_branch;
    UPDATE {schema}.attempts SET accepted = v_identity
    WHERE call_id = p_call_id AND branch = p_branch AND attempt = p_attempt;
    PERFORM {schema}.end_attempt_and_call(p_call_id, p_branch, p_attempt, v_ended, v_ended, p_wins, v_now, p_payload,
        p_size, p_upon, p_at, p_span);
    SELECT (b.outcome).code IS NOT NULL INTO v_final FROM {schema}.call_branches b
    WHERE b.call_id = p_call_id AND b.branch = p_branch;
    UPDATE {schema}.attempts a
    SET accepted_final = v_final,
        accepted_led = (SELECT b.led FROM {schema}.call_branches b WHERE b.call_id = p_call_id AND b.branch = p_branch)
    WHERE a.call_id = p_call_id AND a.branch = p_branch AND a.attempt = p_attempt;
    RETURN QUERY SELECT * FROM {schema}.step_rows('accepted', p_call_id, p_branch, v_before, v_before_ended, v_now, v_final);
END
$$;

-- Whether a timer of p_ttl that started at p_from has run out at p_now.
CREATE OR REPLACE FUNCTION {schema}.has_run_out(p_from bigint, p_ttl bigint, p_now bigint) RETURNS boolean
LANGUAGE sql IMMUTABLE AS $$
    SELECT p_ttl IS NOT NULL AND {schema}.lease_end(p_from, p_ttl) IS NOT NULL
        AND p_now >= {schema}.lease_end(p_from, p_ttl)
$$;

CREATE OR REPLACE FUNCTION {schema}.stop_grace_outcome(p_reason text) RETURNS {schema}.outcome_t
LANGUAGE sql IMMUTABLE AS $$
    SELECT {schema}.plain_outcome(CASE p_reason
        WHEN 'ATTEMPT_TIMEOUT' THEN 'DEADLINE_EXCEEDED'
        WHEN 'PROGRESS_TIMEOUT' THEN 'RESPONDER_FAILED'
        ELSE 'CANCELLED' END)
$$;

-- Ends the branch with `p_source`: at once if no attempt of it is live, else as its pending outcome while its
-- live attempts stop.
CREATE OR REPLACE FUNCTION {schema}.end_branch_or_stop(
    p_call_id text, p_branch text, p_source {schema}.outcome_t, p_yields_to_cancel boolean, p_ends_another boolean,
    p_reason text, p_now bigint
) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF {schema}.has_live_attempt(p_call_id, p_branch) THEN
        PERFORM {schema}.offer_pending(p_call_id, p_branch, p_source, p_yields_to_cancel, p_ends_another);
        PERFORM {schema}.stop_live_attempts(p_call_id, p_branch, coalesce(nullif(p_reason, ''), (p_source).code), p_now);
    ELSE
        PERFORM {schema}.ends_branch(p_call_id, p_branch, p_source, false, p_now, NULL, NULL);
    END IF;
END
$$;

-- Forgets what the last step of the call led to, as a step that applies starts from nothing.
CREATE OR REPLACE FUNCTION {schema}.clear_led(p_call_id text) RETURNS void
LANGUAGE sql AS $$
    UPDATE {schema}.call_branches SET led = NULL WHERE call_id = p_call_id
$$;

CREATE OR REPLACE FUNCTION {schema}.resolve_call(
    p_kind text, p_call_id text, p_branch text, p_attempt integer, p_code text, p_details bytea,
    p_attempt_executed text, p_reason text, p_upon text, p_at bigint, p_span text, p_group text, p_queue_expires bigint
) RETURNS SETOF {schema}.moved_t
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_call {schema}.calls%ROWTYPE;
    v_view {schema}.call_branches%ROWTYPE;
    v_live {schema}.attempts%ROWTYPE;
    v_inv {schema}.invocations%ROWTYPE;
    v_source {schema}.outcome_t := ROW(p_code, NULL, NULL, p_details)::{schema}.outcome_t;
    v_before jsonb;
    v_before_ended integer;
    v_dispatched boolean;
    v_unclaimed boolean;
    v_ended {schema}.outcome_t;
    v_due bigint;
    v_branch text;
    v_timer bigint;
    v_from bigint;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > v_now) FOR UPDATE;
    IF NOT FOUND THEN
        RETURN NEXT {schema}.non_move('stale');
        RETURN;
    END IF;
    SELECT * INTO v_view FROM {schema}.call_branches WHERE call_id = p_call_id AND branch = p_branch;
    IF NOT FOUND OR (v_view.outcome).code IS NOT NULL THEN
        RETURN NEXT {schema}.non_move('stale');
        RETURN;
    END IF;
    v_dispatched := v_call.collect IS NOT NULL;
    v_before := {schema}.observe(p_call_id);
    v_before_ended := {schema}.completed_branches(p_call_id);
    v_unclaimed := v_view.state IN ('ADMITTED', 'WAITING', 'BACKOFF');

    IF p_kind IN ('stream_idle', 'stream_interrupted', 'stream_violated') THEN
        IF v_dispatched OR v_call.exchange_pattern < 2 THEN
            RETURN NEXT {schema}.non_move('invalid',
                'call ' || p_call_id || ' is not a streaming call, which ' || p_kind || ' resolutions end');
            RETURN;
        END IF;
        IF (v_view.pending).code IS NOT NULL THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        IF p_kind = 'stream_idle' THEN
            SELECT due_at INTO v_due FROM {schema}.expiry WHERE kind = 'StreamIdle' AND subject = p_call_id;
            IF v_due IS NULL OR (v_due > v_now AND NOT EXISTS (
                SELECT FROM {schema}.expiry WHERE kind = 'StreamIdle' AND subject = p_call_id AND claim_id IS NOT NULL)) THEN
                RETURN NEXT {schema}.non_move('stale');
                RETURN;
            END IF;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        DELETE FROM {schema}.expiry WHERE kind = 'StreamIdle' AND subject = p_call_id;
        PERFORM {schema}.end_branch_or_stop(p_call_id, p_branch, v_source, false, true, p_reason, v_now);
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    IF p_kind = 'deadline' THEN
        IF v_now < v_call.deadline OR v_call.deadline_applied THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        IF v_dispatched THEN
            IF v_call.state = 'COMPLETED' THEN
                RETURN NEXT {schema}.non_move('stale');
                RETURN;
            END IF;
            PERFORM {schema}.clear_led(p_call_id);
            UPDATE {schema}.calls SET deadline_applied = true WHERE call_id = p_call_id;
            DELETE FROM {schema}.expiry WHERE kind = 'CallDeadline' AND subject = p_call_id;
            FOR v_branch IN SELECT b.branch FROM {schema}.broadcast_branches(p_call_id) b WHERE b.state <> 'COMPLETED'
            LOOP
                IF {schema}.has_live_attempt(p_call_id, v_branch) THEN
                    PERFORM {schema}.end_yielding_to_deadline(p_call_id, v_branch);
                    PERFORM {schema}.offer_pending(p_call_id, v_branch, {schema}.plain_outcome('DEADLINE_EXCEEDED'),
                        false, false);
                    PERFORM {schema}.stop_live_attempts(p_call_id, v_branch, p_reason, v_now);
                ELSE
                    PERFORM {schema}.complete_branch(p_call_id, v_branch, {schema}.plain_outcome('DEADLINE_EXCEEDED'),
                        false, v_now, NULL, NULL);
                END IF;
            END LOOP;
            RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended,
                v_now, NULL, 'INCOMPLETE');
            RETURN;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        IF v_call.broadcast THEN
            v_source := ROW('INCOMPLETE', NULL, NULL, p_details)::{schema}.outcome_t;
        END IF;
        IF {schema}.has_live_attempt(p_call_id, p_branch) THEN
            UPDATE {schema}.calls SET deadline_applied = true WHERE call_id = p_call_id;
            DELETE FROM {schema}.expiry WHERE kind = 'CallDeadline' AND subject = p_call_id;
            PERFORM {schema}.end_yielding_to_deadline(p_call_id, p_branch);
        END IF;
        PERFORM {schema}.end_branch_or_stop(p_call_id, p_branch, v_source, false, false, p_reason, v_now);
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    IF p_kind = 'fail_branch' AND p_branch <> '' THEN
        IF NOT v_dispatched OR (v_call.decided).code IS NOT NULL OR v_view.state <> 'BACKOFF'
           OR p_attempt <> v_view.current_attempt OR v_now >= v_call.deadline
           OR coalesce(v_view.retry_due, 0) > v_now THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        IF p_upon = 'retry' THEN
            PERFORM {schema}.back_off(p_call_id, p_branch, p_at, v_source, v_now);
        ELSE
            PERFORM {schema}.end_branch_or_stop(p_call_id, p_branch, v_source, false, true, p_reason, v_now);
        END IF;
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    IF p_kind IN ('fail_call', 'fail_branch') THEN
        IF (v_dispatched AND p_branch = '') OR (p_branch = '' AND (v_dispatched
           OR NOT {schema}.has_live_attempt(p_call_id, p_branch))) THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        IF p_upon = 'retry' AND NOT v_unclaimed THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        IF p_upon = 'retry' THEN
            PERFORM {schema}.back_off(p_call_id, p_branch, p_at, v_source, v_now);
        ELSE
            PERFORM {schema}.end_branch_or_stop(p_call_id, p_branch, v_source, false, true, p_reason, v_now);
        END IF;
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    IF p_kind = 'fail_unclaimed' THEN
        IF v_dispatched OR NOT v_unclaimed OR p_attempt <> v_view.current_attempt OR v_now >= v_call.deadline
           OR (v_view.state = 'BACKOFF' AND coalesce(v_view.retry_due, 0) > v_now)
           OR (v_view.state = 'WAITING' AND v_call.wait_until IS NOT NULL AND v_now < v_call.wait_until
               AND p_code <> 'INCOMPLETE') THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        IF p_upon = 'retry' THEN
            PERFORM {schema}.back_off(p_call_id, p_branch, p_at, v_source, v_now);
        ELSE
            PERFORM {schema}.end_branch_or_stop(p_call_id, p_branch, v_source, false, true, p_reason, v_now);
        END IF;
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    IF p_kind = 'queue_expired' THEN
        SELECT * INTO v_inv FROM {schema}.invocations WHERE call_id = p_call_id AND branch = p_branch;
        IF v_view.state <> 'QUEUED' OR p_attempt <> v_view.current_attempt OR NOT FOUND
           OR v_now < v_inv.expires_at OR v_now >= v_call.deadline THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        IF p_upon = 'retry' THEN
            PERFORM {schema}.dequeue(p_call_id, p_branch, v_source, v_now);
            PERFORM {schema}.back_off(p_call_id, p_branch, p_at, v_source, v_now);
        ELSE
            PERFORM {schema}.end_branch_or_stop(p_call_id, p_branch, v_source, false, true, p_reason, v_now);
        END IF;
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    IF p_kind = 'reselect' THEN
        SELECT * INTO v_inv FROM {schema}.invocations WHERE call_id = p_call_id AND branch = p_branch;
        IF v_call.broadcast OR v_view.state <> 'QUEUED' OR p_attempt <> v_view.current_attempt OR NOT FOUND
           OR v_now < v_inv.expires_at OR v_now >= v_call.deadline THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        IF v_inv.grp = '*' THEN
            RETURN NEXT {schema}.non_move('invalid',
                'the invocation waits in the unassigned queue, which belongs to no group');
            RETURN;
        END IF;
        IF v_inv.grp = p_group THEN
            RETURN NEXT {schema}.non_move('invalid', 'the invocation already waits in the queue of group ' || p_group);
            RETURN;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        DELETE FROM {schema}.invocations WHERE inv_id = v_inv.inv_id;
        INSERT INTO {schema}.invocations (
            op, grp, call_id, branch, attempt, enqueued_at, expires_at, avoid_session, allowed_groups, prefer_labels,
            prefer_wait
        ) VALUES (v_call.op, p_group, p_call_id, p_branch, p_attempt, {schema}.backend_instant(), p_queue_expires, '', NULL,
                  v_call.prefer_labels, v_call.prefer_wait);
        PERFORM {schema}.schedule_expiry('Queue', {schema}.attempt_subject(p_call_id, p_branch, p_attempt),
            p_queue_expires);
        UPDATE {schema}.call_branches
        SET queued_group = p_group, passed_over = passed_over || v_inv.grp
        WHERE call_id = p_call_id AND branch = p_branch;
        PERFORM {schema}.publish_enqueued(v_call.op, p_group);
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    IF p_kind = 'wait_expired' THEN
        IF v_view.state <> 'WAITING' OR v_call.wait_until IS NULL OR v_now < v_call.wait_until
           OR v_now >= v_call.deadline THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        IF p_upon = 'retry' THEN
            PERFORM {schema}.back_off(p_call_id, p_branch, p_at, v_source, v_now);
        ELSE
            PERFORM {schema}.end_branch_or_stop(p_call_id, p_branch, v_source, false, true, p_reason, v_now);
        END IF;
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    SELECT * INTO v_live FROM {schema}.attempts
    WHERE call_id = p_call_id AND branch = p_branch AND attempt = p_attempt AND ended_at IS NULL FOR UPDATE;
    IF NOT FOUND THEN
        RETURN NEXT {schema}.non_move('stale');
        RETURN;
    END IF;

    IF p_kind IN ('attempt_lost', 'stop_grace_ended', 'fail_attempt') THEN
        IF p_kind = 'attempt_lost' AND v_now < v_live.lease_expires_at THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        IF p_kind = 'stop_grace_ended' THEN
            IF v_live.stop_since IS NULL OR NOT {schema}.has_run_out(v_live.stop_since, v_call.stop_grace, v_now) THEN
                RETURN NEXT {schema}.non_move('stale');
                RETURN;
            END IF;
            v_source := CASE WHEN (v_view.pending).code IS NOT NULL THEN v_view.pending
                ELSE {schema}.stop_grace_outcome(v_live.stop_reason) END;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        v_ended := ROW((v_source).code, p_attempt_executed, NULL, (v_source).details)::{schema}.outcome_t;
        PERFORM {schema}.end_attempt_and_call(p_call_id, p_branch, p_attempt, v_ended, v_source, false, v_now, NULL, NULL,
            p_upon, p_at, p_span);
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    IF p_kind IN ('attempt_timed_out', 'progress_missed') THEN
        IF p_kind = 'attempt_timed_out' THEN
            v_timer := v_call.attempt_timeout;
            v_from := v_live.claimed_at;
        ELSE
            v_timer := v_call.progress_interval;
            v_from := coalesce(v_live.progress_from, v_live.claimed_at);
        END IF;
        IF v_live.stop_since IS NOT NULL OR NOT {schema}.has_run_out(v_from, v_timer, v_now) THEN
            RETURN NEXT {schema}.non_move('stale');
            RETURN;
        END IF;
        PERFORM {schema}.clear_led(p_call_id);
        IF p_upon = 'stop_retry' THEN
            PERFORM {schema}.stop_one(p_call_id, p_branch, p_attempt, p_reason, v_now);
            PERFORM {schema}.back_off(p_call_id, p_branch, p_at, {schema}.stop_grace_outcome(p_reason), v_now);
        ELSE
            PERFORM {schema}.end_branch_or_stop(p_call_id, p_branch, v_source, true, true, p_reason, v_now);
        END IF;
        RETURN QUERY SELECT * FROM {schema}.step_rows('applied', p_call_id, p_branch, v_before, v_before_ended, v_now,
            NULL);
        RETURN;
    END IF;

    RAISE EXCEPTION 'resolve: unknown resolution %', p_kind;
END
$$;

-- A pending outcome the call deadline replaces becomes the DEADLINE_EXCEEDED the deadline decides.
CREATE OR REPLACE FUNCTION {schema}.end_yielding_to_deadline(p_call_id text, p_branch text) RETURNS void
LANGUAGE sql AS $$
    UPDATE {schema}.call_branches SET pending = NULL, pending_kind = NULL
    WHERE call_id = p_call_id AND branch = p_branch AND pending_kind IN ('yields_to_cancel', 'ends_another_attempt')
$$;

CREATE OR REPLACE FUNCTION {schema}.cancel_call(
    p_selector text, p_target text, p_reason text, p_by text, p_code text
) RETURNS SETOF {schema}.moved_t
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_call_id text := p_target;
    v_call {schema}.calls%ROWTYPE;
    v_cancelled {schema}.outcome_t := {schema}.plain_outcome(p_code);
    v_before jsonb;
    v_before_ended integer;
    v_branch text;
    v_head {schema}.moved_t;
    v_running boolean;
    v_outcome {schema}.outcome_t;
BEGIN
    IF p_selector = 'record' THEN
        SELECT r.r_call_id INTO v_call_id FROM {schema}.dedup_record_of(p_target) r;
        IF NOT FOUND THEN
            RETURN NEXT {schema}.non_move('not_found');
            RETURN;
        END IF;
    END IF;
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = v_call_id AND (expires_at IS NULL OR expires_at > v_now) FOR UPDATE;
    IF NOT FOUND THEN
        RETURN NEXT {schema}.non_move('not_found');
        RETURN;
    END IF;
    IF v_call.collect IS NOT NULL THEN
        IF (v_call.decided).code IS NOT NULL THEN
            v_head := {schema}.call_move('finished', 'replay', v_call_id, v_call.state, NULL, NULL);
            v_head.a_code := (v_call.decided).code;
            v_head.a_executed := (v_call.decided).executed;
            v_head.a_attempts := (v_call.decided).attempts;
            v_head.a_details := (v_call.decided).details;
            RETURN NEXT v_head;
            RETURN;
        END IF;
        v_before := {schema}.observe(v_call_id);
        v_before_ended := {schema}.completed_branches(v_call_id);
        UPDATE {schema}.call_branches SET led = NULL WHERE call_id = v_call_id;
        UPDATE {schema}.calls SET cancel_at = v_now, cancel_reason = p_reason, cancel_by = p_by WHERE call_id = v_call_id;
        FOR v_branch IN SELECT b.branch FROM {schema}.broadcast_branches(v_call_id) b WHERE b.state <> 'COMPLETED' LOOP
            IF {schema}.has_live_attempt(v_call_id, v_branch) THEN
                PERFORM {schema}.yield_to_cancel(v_call_id, v_branch, v_now);
                PERFORM {schema}.offer_pending(v_call_id, v_branch, v_cancelled, false, false);
                PERFORM {schema}.stop_live_attempts(v_call_id, v_branch, p_reason, v_now);
            ELSE
                PERFORM {schema}.complete_branch(v_call_id, v_branch, v_cancelled, false, v_now, NULL, NULL);
            END IF;
        END LOOP;
        FOR v_head IN SELECT * FROM {schema}.step_rows('stopping', v_call_id, '', v_before, v_before_ended, v_now, NULL,
            'CANCELLED') LOOP
            IF v_head.tag = 'stopping' AND v_head.entered_state = 'COMPLETED' THEN
                v_head.tag := 'finished';
                v_head.a_code := v_head.out_code;
                v_head.a_executed := v_head.out_executed;
                v_head.a_attempts := v_head.out_attempts;
                v_head.a_details := v_head.out_details;
            END IF;
            RETURN NEXT v_head;
        END LOOP;
        RETURN;
    END IF;
    IF (v_call.outcome).code IS NOT NULL THEN
        v_head := {schema}.call_move('finished', 'replay', v_call_id, v_call.state, NULL, NULL);
        v_head.a_code := (v_call.outcome).code;
        v_head.a_executed := (v_call.outcome).executed;
        v_head.a_attempts := (v_call.outcome).attempts;
        v_head.a_details := (v_call.outcome).details;
        RETURN NEXT v_head;
        RETURN;
    END IF;
    v_running := {schema}.has_live_attempt(v_call_id, '');
    IF v_running AND v_call.cancel_at IS NOT NULL THEN
        RETURN NEXT {schema}.call_move('stopping', 'replay', v_call_id, v_call.state, NULL, NULL);
        RETURN QUERY SELECT * FROM {schema}.attempt_standing(v_call_id, '', NULL);
        RETURN;
    END IF;
    v_before := {schema}.observe(v_call_id);
    v_before_ended := 0;
    UPDATE {schema}.call_branches SET led = NULL WHERE call_id = v_call_id;
    UPDATE {schema}.calls SET cancel_at = v_now, cancel_reason = p_reason, cancel_by = p_by WHERE call_id = v_call_id;
    IF NOT v_running THEN
        v_outcome := {schema}.complete_call(v_call_id, '', v_cancelled, false, v_now, NULL, NULL);
        v_head := {schema}.call_move('finished', 'new', v_call_id, v_before ->> 'state', NULL, NULL);
        v_head.a_code := (v_outcome).code;
        v_head.a_executed := (v_outcome).executed;
        v_head.a_attempts := (v_outcome).attempts;
        v_head.a_details := (v_outcome).details;
        RETURN NEXT v_head;
    ELSE
        PERFORM {schema}.yield_to_cancel(v_call_id, '', v_now);
        PERFORM {schema}.offer_pending(v_call_id, '', v_cancelled, false, false);
        PERFORM {schema}.stop_live_attempts(v_call_id, '', p_reason, v_now);
        RETURN NEXT {schema}.call_move('stopping', 'new', v_call_id, v_before ->> 'state', NULL, NULL);
    END IF;
    RETURN QUERY SELECT * FROM {schema}.attempt_moves(v_call_id, v_before);
END
$$;

-- Renews the leases of attempts and records the progress they report. One row for each entry in the order given: its
-- state, and for a stopping attempt the reason it stops; or the position of the entry whose lease reaches beyond the
-- time range.
--
-- The call rows are locked only of the calls an entry reports for or that the batch names twice, in the order of
-- their ids, so that a batch that only renews leases does not make a claim pass a call over. The attempt rows
-- follow in the order of their call, branch and attempt. Every other writer of an attempt row holds the call row
-- of that attempt and no other call's attempt, and takes the attempt row before the expiry entries of the attempt
-- as this batch does; the batch holds at most one attempt of a call whose row it does not hold, so none waits for
-- a row the other holds.
CREATE OR REPLACE FUNCTION {schema}.progress_attempts(
    p_call_ids text[], p_branches text[], p_attempts integer[], p_sessions text[], p_nodes text[], p_ttls bigint[],
    p_reported boolean[], p_percents integer[], p_messages text[], p_report_ids text[]
) RETURNS TABLE (r_tag text, r_detail text)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_index integer;
    v_lease bigint;
    v_call {schema}.calls%ROWTYPE;
    v_attempt {schema}.attempts%ROWTYPE;
    v_key text;
    v_due bigint;
    v_reported text[] := '{}';
    v_call_id text;
BEGIN
    FOR v_index IN 1 .. coalesce(cardinality(p_call_ids), 0) LOOP
        IF {schema}.lease_end(v_now, p_ttls[v_index]) IS NULL THEN
            RETURN QUERY SELECT 'beyond_time_range'::text, v_index || ':' || v_now;
            RETURN;
        END IF;
    END LOOP;
    PERFORM 1 FROM {schema}.calls WHERE call_id IN (
        SELECT e.call_id FROM unnest(p_call_ids, p_reported) AS e (call_id, reported)
        GROUP BY e.call_id HAVING bool_or(e.reported) OR count(*) > 1
    ) ORDER BY call_id FOR UPDATE;
    PERFORM 1 FROM {schema}.attempts a
    JOIN unnest(p_call_ids, p_branches, p_attempts) AS e (call_id, branch, attempt)
        ON a.call_id = e.call_id AND a.branch = e.branch AND a.attempt = e.attempt
    WHERE a.ended_at IS NULL ORDER BY a.call_id, a.branch, a.attempt FOR UPDATE OF a;
    FOR v_index IN 1 .. coalesce(cardinality(p_call_ids), 0) LOOP
        SELECT * INTO v_call FROM {schema}.calls
        WHERE call_id = p_call_ids[v_index] AND (expires_at IS NULL OR expires_at > v_now);
        IF NOT FOUND OR (v_call.outcome).code IS NOT NULL THEN
            RETURN QUERY SELECT 'gone'::text, NULL::text;
            CONTINUE;
        END IF;
        SELECT a.* INTO v_attempt FROM {schema}.attempts a
        WHERE a.call_id = p_call_ids[v_index] AND a.branch = p_branches[v_index] AND a.attempt = p_attempts[v_index]
          AND a.ended_at IS NULL;
        IF NOT FOUND OR v_attempt.lease_expires_at <= v_now OR NOT (
            v_attempt.session_id = p_sessions[v_index] OR EXISTS (
                SELECT FROM {schema}.registrations r
                WHERE r.reg_id = v_attempt.reg_id AND r.session_id = p_sessions[v_index] AND r.expires_at > v_now
                  AND r.client_id = v_attempt.client_id)) THEN
            RETURN QUERY SELECT 'gone'::text, NULL::text;
            CONTINUE;
        END IF;
        v_lease := {schema}.lease_end(v_now, p_ttls[v_index]);
        UPDATE {schema}.attempts
        SET session_id = p_sessions[v_index], node_id = p_nodes[v_index], lease_expires_at = v_lease
        WHERE call_id = v_attempt.call_id AND branch = v_attempt.branch AND attempt = v_attempt.attempt;
        PERFORM {schema}.schedule_expiry('AttemptLease',
            {schema}.attempt_subject(v_attempt.call_id, v_attempt.branch, v_attempt.attempt), v_lease);
        v_key := v_attempt.attempt || ':' || p_report_ids[v_index];
        IF p_reported[v_index] AND coalesce((SELECT b.progress_key FROM {schema}.call_branches b
                WHERE b.call_id = v_attempt.call_id AND b.branch = v_attempt.branch), '') <> v_key THEN
            UPDATE {schema}.attempts SET progress_from = v_now
            WHERE call_id = v_attempt.call_id AND branch = v_attempt.branch AND attempt = v_attempt.attempt;
            UPDATE {schema}.calls
            SET progress_percent = p_percents[v_index], progress_message = p_messages[v_index], progress_at = v_now
            WHERE call_id = v_attempt.call_id;
            UPDATE {schema}.call_branches SET progress_key = v_key
            WHERE call_id = v_attempt.call_id AND branch = v_attempt.branch;
            v_due := {schema}.lease_end(v_now, v_call.progress_interval);
            IF v_due IS NOT NULL AND v_attempt.stop_since IS NULL THEN
                PERFORM {schema}.schedule_expiry('Progress',
                    {schema}.attempt_subject(v_attempt.call_id, v_attempt.branch, v_attempt.attempt), v_due);
            END IF;
            IF NOT (v_attempt.call_id = ANY (v_reported)) THEN
                v_reported := v_reported || v_attempt.call_id;
            END IF;
        END IF;
        IF v_attempt.stop_since IS NOT NULL THEN
            RETURN QUERY SELECT 'cancel_requested'::text, v_attempt.stop_reason;
        ELSE
            RETURN QUERY SELECT 'running'::text, NULL::text;
        END IF;
    END LOOP;
    FOREACH v_call_id IN ARRAY v_reported LOOP
        PERFORM {schema}.publish_call_changed(v_call_id, 'RUNNING');
    END LOOP;
END
$$;
