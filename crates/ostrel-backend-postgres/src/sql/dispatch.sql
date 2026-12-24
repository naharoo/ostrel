-- Queues the invocation of an attempt of a branch until p_queue_expires_at as the branch's current attempt.
-- The queues come last in the lock order, after the call's row.
CREATE OR REPLACE FUNCTION {schema}.enqueue_invocation(
    p_call {schema}.calls, p_branch text, p_group text, p_attempt integer, p_queue_expires_at bigint, p_now bigint,
    p_avoid text, p_allowed text[], p_span text, p_labels text[], p_wait bigint
) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO {schema}.dispatched_attempts (call_id, branch, attempt, span_id, queued_at)
    VALUES (p_call.call_id, p_branch, p_attempt, p_span, p_now)
    ON CONFLICT (call_id, branch, attempt) DO UPDATE SET span_id = EXCLUDED.span_id, queued_at = EXCLUDED.queued_at;
    INSERT INTO {schema}.invocations (
        op, grp, call_id, branch, attempt, enqueued_at, expires_at, avoid_session, allowed_groups, prefer_labels, prefer_wait
    ) VALUES (
        p_call.op, p_group, p_call.call_id, p_branch, p_attempt, p_now, p_queue_expires_at, coalesce(p_avoid, ''),
        p_allowed, p_labels, p_wait
    );
    INSERT INTO {schema}.expiry (kind, subject, due_at)
    VALUES ('Queue', p_call.call_id || '|' || p_branch || '|' || p_attempt, p_queue_expires_at)
    ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    UPDATE {schema}.call_branches
    SET current_attempt = p_attempt, state = 'QUEUED', queued_group = p_group, passed_over = '{}'
    WHERE call_id = p_call.call_id AND branch = p_branch;
    PERFORM {schema}.publish_event('queue:' || p_call.op || ':' || p_group, '{}');
END
$$;

-- The part of a dispatch of a unicast call that is not the queueing: the watchdogs of its dispatch no longer
-- watch it, and the preference it was dispatched with stays on it for the invocations queued again.
CREATE OR REPLACE FUNCTION {schema}.leave_for_dispatch(p_call_id text, p_labels text[], p_wait bigint) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM {schema}.expiry WHERE kind IN ('Dispatch', 'Wait') AND subject = p_call_id;
    DELETE FROM {schema}.expiry WHERE kind = 'RetryDue' AND starts_with(subject, p_call_id || '|');
    UPDATE {schema}.call_branches SET retry_due = NULL WHERE call_id = p_call_id;
    UPDATE {schema}.calls SET prefer_labels = p_labels, prefer_wait = p_wait WHERE call_id = p_call_id;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.dispatch_call(
    p_call_id text, p_branch text, p_group text, p_attempt integer, p_queue_expires_at bigint, p_avoid text,
    p_allowed text[], p_mode text, p_span text, p_labels text[], p_wait bigint, p_names text[], p_spans text[],
    p_collect text
) RETURNS TABLE (
    r_tag text, r_made text, r_left text, r_entered text, r_op text, r_pattern integer, r_admitted_at bigint,
    r_sampled boolean, r_trace_id text, r_detail text
)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_call {schema}.calls%ROWTYPE;
    v_unicast {schema}.call_branches%ROWTYPE;
    v_branch {schema}.call_branches%ROWTYPE;
    v_left text;
    v_state text;
    v_index integer;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > v_now) FOR UPDATE;
    IF NOT FOUND OR v_now >= v_call.deadline THEN
        RETURN QUERY SELECT 'stale'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::integer,
            NULL::bigint, NULL::boolean, NULL::text, NULL::text;
        RETURN;
    END IF;
    v_left := v_call.state;
    SELECT * INTO v_unicast FROM {schema}.call_branches WHERE call_id = p_call_id AND branch = '';

    IF p_mode = 'one' THEN
        IF v_call.broadcast THEN
            RETURN QUERY SELECT 'invalid'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::integer,
                NULL::bigint, NULL::boolean, NULL::text,
                'call ' || p_call_id || ' is a Broadcast: it takes a Broadcast target or one of its branches';
            RETURN;
        END IF;
    ELSIF NOT v_call.broadcast THEN
        RETURN QUERY SELECT 'invalid'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::integer,
            NULL::bigint, NULL::boolean, NULL::text,
            'call ' || p_call_id || ' is unicast: it has no Broadcast target and no branch ' || p_branch;
        RETURN;
    END IF;

    IF p_mode = 'branch' THEN
        IF NOT EXISTS (SELECT FROM {schema}.call_branches WHERE call_id = p_call_id AND branch = p_branch) THEN
            RETURN QUERY SELECT 'invalid'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::integer,
                NULL::bigint, NULL::boolean, NULL::text, 'call ' || p_call_id || ' has no branch ' || p_branch;
            RETURN;
        END IF;
        SELECT * INTO v_branch FROM {schema}.call_branches WHERE call_id = p_call_id AND branch = p_branch;
        IF (v_call.decided).code IS NOT NULL OR v_branch.state <> 'BACKOFF' OR v_branch.current_attempt <> p_attempt
           OR coalesce(v_branch.retry_due, 0) > v_now THEN
            RETURN QUERY SELECT 'stale'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::integer,
                NULL::bigint, NULL::boolean, NULL::text, NULL::text;
            RETURN;
        END IF;
        DELETE FROM {schema}.expiry WHERE kind = 'RetryDue' AND subject = p_call_id || '|' || p_branch;
        UPDATE {schema}.call_branches SET retry_due = NULL WHERE call_id = p_call_id AND branch = p_branch;
        PERFORM {schema}.enqueue_invocation(v_call, p_branch, p_group, p_attempt, p_queue_expires_at, v_now, p_avoid,
            NULL, p_span, NULL, NULL);
        v_state := {schema}.derived_state(p_call_id);
        IF v_state <> v_left THEN
            UPDATE {schema}.calls SET state = v_state WHERE call_id = p_call_id;
            PERFORM {schema}.publish_call_changed(p_call_id, v_state);
        END IF;
        RETURN QUERY SELECT 'applied'::text, 'new'::text, v_left, v_state, v_call.op, v_call.exchange_pattern,
            v_call.admitted_at, v_call.sampled, v_call.trace_id, NULL::text;
        RETURN;
    END IF;

    IF (p_mode = 'broadcast' AND v_call.collect IS NOT NULL)
        OR (v_left NOT IN ('ADMITTED', 'WAITING')
            AND NOT (v_left = 'BACKOFF' AND v_unicast.current_attempt = p_attempt))
        OR (v_unicast.state = 'BACKOFF' AND coalesce(v_unicast.retry_due, 0) > v_now) THEN
        RETURN QUERY SELECT 'stale'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::integer,
            NULL::bigint, NULL::boolean, NULL::text, NULL::text;
        RETURN;
    END IF;

    PERFORM {schema}.leave_for_dispatch(p_call_id, CASE WHEN p_mode = 'one' THEN p_labels END,
        CASE WHEN p_mode = 'one' THEN p_wait END);
    IF p_mode = 'one' THEN
        PERFORM {schema}.enqueue_invocation(v_call, '', p_group, p_attempt, p_queue_expires_at, v_now, p_avoid,
            p_allowed, p_span, p_labels, p_wait);
    ELSE
        UPDATE {schema}.call_branches SET state = 'COMPLETED' WHERE call_id = p_call_id AND branch = '';
        UPDATE {schema}.calls SET collect = p_collect WHERE call_id = p_call_id;
        FOR v_index IN 1 .. cardinality(p_names) LOOP
            INSERT INTO {schema}.call_branches (
                call_id, branch, state, current_attempt, retries, redeliveries, position, retry_attempts,
                retry_scheduled, retry_due_at
            ) VALUES (
                p_call_id, p_names[v_index], 'QUEUED', p_attempt, p_attempt - 1, 0, v_index,
                CASE WHEN v_index = 1 THEN v_unicast.retry_attempts ELSE '{}' END,
                CASE WHEN v_index = 1 THEN v_unicast.retry_scheduled ELSE '{}' END,
                CASE WHEN v_index = 1 THEN v_unicast.retry_due_at ELSE '{}' END);
            PERFORM {schema}.enqueue_invocation(v_call, p_names[v_index], p_names[v_index], p_attempt,
                p_queue_expires_at, v_now, p_avoid, NULL, p_spans[v_index], NULL, NULL);
        END LOOP;
    END IF;
    UPDATE {schema}.calls SET state = 'QUEUED' WHERE call_id = p_call_id;
    PERFORM {schema}.publish_call_changed(p_call_id, 'QUEUED');
    RETURN QUERY SELECT 'applied'::text, 'new'::text, v_left, 'QUEUED'::text, v_call.op, v_call.exchange_pattern,
        v_call.admitted_at, v_call.sampled, v_call.trace_id, NULL::text;
END
$$;
