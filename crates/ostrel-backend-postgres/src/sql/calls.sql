-- The composite types the call path stores and answers with: created once, as a type has no IF NOT EXISTS.
DO $$
BEGIN
    IF to_regtype('{schema}.outcome_t') IS NULL THEN
        CREATE TYPE {schema}.outcome_t AS (code text, executed text, attempts integer, details bytea);
    END IF;
    IF to_regtype('{schema}.led_t') IS NULL THEN
        CREATE TYPE {schema}.led_t AS (kind text, outcome {schema}.outcome_t, attempt integer, at bigint, grp text);
    END IF;
    IF to_regtype('{schema}.moved_t') IS NULL THEN
        CREATE TYPE {schema}.moved_t AS (
            tag text, kind text, made text, call_id text, left_state text, entered_state text, op text, pattern integer,
            admitted_at bigint, sampled boolean, trace_id text,
            out_code text, out_executed text, out_attempts integer, out_details bytea,
            led_kind text, led_code text, led_executed text, led_attempts integer, led_details bytea, led_attempt integer,
            led_at bigint, led_group text,
            is_final boolean, detail text,
            branch text, attempt integer, grp text, phase_left text, phase_entered text,
            a_code text, a_executed text, a_attempts integer, a_details bytea
        );
    END IF;
END
$$;

CREATE TABLE IF NOT EXISTS {schema}.calls (
    call_id text PRIMARY KEY,
    op text NOT NULL,
    init bytea NOT NULL,
    forwarded_token bytea,
    admitted_at bigint NOT NULL,
    deadline bigint NOT NULL,
    dispatch_grace bigint NOT NULL,
    state text NOT NULL,
    wait_until bigint,
    wait_due bigint,
    expires_at bigint,
    span_id text NOT NULL,
    tenant text NOT NULL,
    scope text NOT NULL,
    client_id text NOT NULL,
    exchange_pattern integer NOT NULL,
    timeout_ms bigint NOT NULL,
    encrypt_payloads boolean NOT NULL,
    attempt_timeout bigint,
    progress_interval bigint,
    stop_grace bigint,
    stream_idle bigint,
    result_retention bigint NOT NULL,
    caller_node text NOT NULL,
    broadcast boolean NOT NULL,
    group_limit_default bigint,
    group_limit_groups text[] NOT NULL,
    group_limit_values bigint[] NOT NULL,
    dedup text,
    request_hash text,
    dedup_window bigint,
    max_cached bigint,
    sampled boolean NOT NULL,
    trace_id text NOT NULL,
    prefer_labels text[],
    prefer_wait bigint,
    collect text,
    cancel_at bigint,
    cancel_reason text,
    cancel_by text,
    deadline_applied boolean NOT NULL DEFAULT false,
    outcome {schema}.outcome_t,
    decided {schema}.outcome_t,
    decided_size bigint,
    progress_percent integer,
    progress_message text,
    progress_at bigint,
    result bytea,
    result_size bigint,
    completed_at bigint,
    result_dropped boolean NOT NULL DEFAULT false
);
-- The calls a claim must serialise on their group for: those of an op that carry a group limit and have not ended.
CREATE INDEX IF NOT EXISTS calls_limited_by_op ON {schema}.calls (op)
    WHERE state <> 'COMPLETED' AND (group_limit_default IS NOT NULL OR cardinality(group_limit_groups) > 0);
CREATE INDEX IF NOT EXISTS calls_by_op ON {schema}.calls (op) WHERE state <> 'COMPLETED';
-- The listing of calls reads the ids in byte order, which the primary key's collation does not give.
CREATE INDEX IF NOT EXISTS calls_by_id_bytes ON {schema}.calls (call_id COLLATE "C");
-- The sweeps read the calls that have expired, oldest first: all of them, and those whose result is not dropped yet.
CREATE INDEX IF NOT EXISTS calls_by_expiry ON {schema}.calls (expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS calls_results_due ON {schema}.calls (expires_at) WHERE expires_at IS NOT NULL AND NOT result_dropped;

CREATE TABLE IF NOT EXISTS {schema}.call_branches (
    call_id text NOT NULL,
    branch text NOT NULL,
    state text NOT NULL,
    current_attempt integer NOT NULL,
    retries integer NOT NULL,
    redeliveries integer NOT NULL,
    retry_due bigint,
    queued_group text,
    passed_over text[] NOT NULL DEFAULT '{}',
    position integer NOT NULL DEFAULT 0,
    pending {schema}.outcome_t,
    pending_kind text,
    outcome {schema}.outcome_t,
    payload bytea,
    size bigint,
    decided {schema}.outcome_t,
    decided_payload bytea,
    led {schema}.led_t,
    retry_attempts integer[] NOT NULL DEFAULT '{}',
    retry_scheduled bigint[] NOT NULL DEFAULT '{}',
    retry_due_at bigint[] NOT NULL DEFAULT '{}',
    progress_key text,
    PRIMARY KEY (call_id, branch)
);

-- The order in which the sweep of Dedup Records looks at the records of calls in flight: the oldest looked at
-- first, and a record of a call that lives goes to the back by taking the next number.
CREATE SEQUENCE IF NOT EXISTS {schema}.dedup_looks;

CREATE TABLE IF NOT EXISTS {schema}.dedup_records (
    name text PRIMARY KEY,
    call_id text NOT NULL,
    request_hash text NOT NULL,
    state text NOT NULL,
    cached boolean NOT NULL,
    admitted_at bigint NOT NULL,
    expires_at bigint,
    looked_at bigint NOT NULL DEFAULT nextval('{schema}.dedup_looks')
);
CREATE INDEX IF NOT EXISTS dedup_by_expiry ON {schema}.dedup_records (expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS dedup_in_flight ON {schema}.dedup_records (looked_at) WHERE state = 'IN_FLIGHT';

CREATE TABLE IF NOT EXISTS {schema}.admit_answers (
    call_id text PRIMARY KEY,
    kind text NOT NULL,
    original_call_id text NOT NULL,
    state text NOT NULL,
    cached boolean NOT NULL,
    init bytea NOT NULL,
    admitted_at bigint NOT NULL DEFAULT 0,
    deadline bigint NOT NULL,
    dispatch_grace bigint NOT NULL,
    request_hash text NOT NULL,
    expires_at bigint NOT NULL
);
ALTER TABLE {schema}.admit_answers ADD COLUMN IF NOT EXISTS admitted_at bigint NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS admit_answers_by_expiry ON {schema}.admit_answers (expires_at);

CREATE TABLE IF NOT EXISTS {schema}.quota_rates (
    key text PRIMARY KEY,
    tat bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS quota_rates_by_arrival ON {schema}.quota_rates (tat);

CREATE TABLE IF NOT EXISTS {schema}.quota_slots (
    key text NOT NULL,
    call_id text NOT NULL,
    taken_at bigint NOT NULL,
    PRIMARY KEY (key, call_id)
);
CREATE INDEX IF NOT EXISTS quota_slots_by_taken ON {schema}.quota_slots (taken_at);

-- One row for each attempt that was dispatched, claimed or not: the span id of its dispatch and when it was queued.
CREATE TABLE IF NOT EXISTS {schema}.dispatched_attempts (
    call_id text NOT NULL,
    branch text NOT NULL,
    attempt integer NOT NULL,
    span_id text NOT NULL,
    queued_at bigint NOT NULL,
    unclaimed_at bigint,
    unclaimed_outcome {schema}.outcome_t,
    unclaimed_group text,
    PRIMARY KEY (call_id, branch, attempt)
);

-- The queues of every op and group; the group `*` is the op's unassigned queue. A claim reads one queue oldest
-- first, which is what the index orders.
CREATE TABLE IF NOT EXISTS {schema}.invocations (
    inv_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    op text NOT NULL,
    grp text NOT NULL,
    call_id text NOT NULL,
    branch text NOT NULL,
    attempt integer NOT NULL,
    enqueued_at bigint NOT NULL,
    expires_at bigint NOT NULL,
    avoid_session text NOT NULL,
    allowed_groups text[],
    prefer_labels text[],
    prefer_wait bigint
);
CREATE INDEX IF NOT EXISTS invocations_queue ON {schema}.invocations (op, grp, enqueued_at, inv_id);
CREATE INDEX IF NOT EXISTS invocations_by_call ON {schema}.invocations (call_id);

-- One row for each attempt a registration claimed.
CREATE TABLE IF NOT EXISTS {schema}.attempts (
    call_id text NOT NULL,
    branch text NOT NULL,
    attempt integer NOT NULL,
    op text NOT NULL,
    grp text NOT NULL,
    reg_id text NOT NULL,
    client_id text NOT NULL,
    session_id text NOT NULL,
    node_id text NOT NULL,
    label_names text[] NOT NULL,
    label_values text[] NOT NULL,
    claimed_at bigint NOT NULL,
    lease_expires_at bigint NOT NULL,
    span_id text NOT NULL,
    ended_at bigint,
    stop_reason text,
    stop_since bigint,
    outcome {schema}.outcome_t,
    progress_from bigint,
    redelivered boolean NOT NULL DEFAULT false,
    accepted bytea,
    accepted_final boolean,
    accepted_led {schema}.led_t,
    PRIMARY KEY (call_id, branch, attempt)
);
CREATE INDEX IF NOT EXISTS attempts_running ON {schema}.attempts (op, grp) WHERE ended_at IS NULL;

-- Locks the keys of the quotas of a call, rates and slots alike, in the order of their hashes, so that two
-- admissions that share keys take them in one order whatever order their quotas list them in.
CREATE OR REPLACE FUNCTION {schema}.lock_quota_keys(p_kinds text[], p_keys text[]) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_key bigint;
BEGIN
    FOR v_key IN
        SELECT DISTINCT hashtextextended('{schema}.quota:' || q.kind || ':' || q.key, 0) AS key
        FROM unnest(p_kinds, p_keys) AS q(kind, key) ORDER BY key
    LOOP
        PERFORM pg_advisory_xact_lock(v_key);
    END LOOP;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.holds_slot(p_call_id text, p_now bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT FROM {schema}.calls c
        WHERE c.call_id = p_call_id AND c.state <> 'COMPLETED' AND (c.expires_at IS NULL OR c.expires_at > p_now)
    )
$$;

-- The first rate quota that refuses a call at p_now (its name and the microseconds to wait), or none.
CREATE OR REPLACE FUNCTION {schema}.throttling_rate(
    p_now bigint, p_kinds text[], p_names text[], p_keys text[], p_intervals bigint[], p_tolerances bigint[]
) RETURNS TABLE (r_quota text, r_retry_after bigint)
LANGUAGE sql STABLE AS $$
    SELECT q.name, greatest(coalesce(r.tat, p_now), p_now) - q.tolerance - p_now
    FROM unnest(p_kinds, p_names, p_keys, p_intervals, p_tolerances) WITH ORDINALITY
         AS q(kind, name, key, interval, tolerance, position)
    LEFT JOIN {schema}.quota_rates r ON r.key = q.key
    WHERE q.kind = 'rate' AND p_now < greatest(coalesce(r.tat, p_now), p_now) - q.tolerance
    ORDER BY q.position
    LIMIT 1
$$;

CREATE OR REPLACE FUNCTION {schema}.consume_rates(
    p_now bigint, p_kinds text[], p_keys text[], p_intervals bigint[]
) RETURNS void
LANGUAGE sql AS $$
    INSERT INTO {schema}.quota_rates (key, tat)
    SELECT q.key, greatest(coalesce(r.tat, p_now), p_now) + q.interval
    FROM unnest(p_kinds, p_keys, p_intervals) AS q(kind, key, interval)
    LEFT JOIN {schema}.quota_rates r ON r.key = q.key
    WHERE q.kind = 'rate'
    ON CONFLICT (key) DO UPDATE SET tat = EXCLUDED.tat
$$;

-- Deletes a call and everything that hangs on it, as the Redis Backend deletes its call hash: the call row first,
-- then the queued invocations, then the entries of its timers, then the rows of its attempts and branches. The
-- invocations go before the entries because a claim that finds an invocation stale deletes the invocation and then
-- its Queue entry, and the two orders against each other would deadlock. A call id that is admitted again once its
-- call has expired starts from nothing, with no row of the first call left to meet the new one.
CREATE OR REPLACE FUNCTION {schema}.purge_call(p_call_id text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_attempts text[];
    v_branches text[];
BEGIN
    DELETE FROM {schema}.calls WHERE call_id = p_call_id;
    DELETE FROM {schema}.invocations WHERE call_id = p_call_id;
    SELECT coalesce(array_agg(ids.id), '{}') INTO v_attempts FROM (
        SELECT d.call_id || '|' || d.branch || '|' || d.attempt AS id
        FROM {schema}.dispatched_attempts d WHERE d.call_id = p_call_id
        UNION
        SELECT a.call_id || '|' || a.branch || '|' || a.attempt FROM {schema}.attempts a WHERE a.call_id = p_call_id
    ) AS ids;
    SELECT coalesce(array_agg(b.call_id || '|' || b.branch), '{}') INTO v_branches
    FROM {schema}.call_branches b WHERE b.call_id = p_call_id;
    DELETE FROM {schema}.expiry
    WHERE (kind IN ('Dispatch', 'CallDeadline', 'Wait', 'StreamIdle') AND subject = p_call_id)
       OR (kind IN ('AttemptLease', 'AttemptTimeout', 'Progress', 'StopGrace', 'Queue') AND subject = ANY (v_attempts))
       OR (kind = 'RetryDue' AND subject = ANY (v_branches));
    DELETE FROM {schema}.attempts WHERE call_id = p_call_id;
    DELETE FROM {schema}.dispatched_attempts WHERE call_id = p_call_id;
    DELETE FROM {schema}.call_branches WHERE call_id = p_call_id;
END
$$;

DROP FUNCTION IF EXISTS {schema}.admit(text,text,bytea,bigint,bigint,bigint,bigint,bigint,bigint,text,text,text,text,text,bigint,bigint,bigint,text[],bigint[],boolean,integer,text,bigint,text,text[],text[],text[],bigint[],bigint[],bytea,boolean,text,bigint,boolean);

CREATE OR REPLACE FUNCTION {schema}.admit(
    p_call_id text, p_op text, p_init bytea, p_timeout bigint, p_dispatch_grace bigint,
    p_attempt_timeout bigint, p_progress_interval bigint, p_stop_grace bigint, p_result_retention bigint,
    p_tenant text, p_scope text, p_client_id text,
    p_dedup text, p_request_hash text, p_dedup_window bigint, p_max_cached bigint,
    p_group_limit_default bigint, p_group_limit_groups text[], p_group_limit_values bigint[], p_broadcast boolean, p_exchange_pattern integer, p_span_id text, p_stream_idle bigint,
    p_caller_node text,
    p_quota_kinds text[], p_quota_names text[], p_quota_keys text[], p_quota_firsts bigint[], p_quota_seconds bigint[],
    p_forwarded_token bytea, p_sampled boolean, p_trace_id text, p_timeout_ms bigint, p_encrypt boolean
) RETURNS TABLE (
    r_tag text, r_call_id text, r_state text, r_cached boolean, r_quota text, r_number bigint,
    r_init bytea, r_deadline bigint, r_dispatch_grace bigint, r_dedup text, r_request_hash text
)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_stored {schema}.calls%ROWTYPE;
    v_answer {schema}.admit_answers%ROWTYPE;
    v_held {schema}.dedup_records%ROWTYPE;
    v_throttle record;
    v_due bigint;
    v_deadline bigint;
    v_kind text;
    v_intervals bigint[];
    v_tolerances bigint[];
    v_slot record;
    v_held_count bigint;
BEGIN
    PERFORM {schema}.lock_ops(ARRAY[p_op], false);
    PERFORM pg_advisory_xact_lock(hashtextextended('{schema}.call:' || p_call_id, 0));
    IF p_dedup IS NOT NULL THEN
        PERFORM pg_advisory_xact_lock(hashtextextended('{schema}.dedup:' || p_dedup, 0));
    END IF;
    PERFORM {schema}.lock_quota_keys(p_quota_kinds, p_quota_keys);

    SELECT * INTO v_stored FROM {schema}.calls WHERE call_id = p_call_id;
    IF FOUND AND (v_stored.expires_at IS NULL OR v_stored.expires_at > v_now) THEN
        RETURN QUERY SELECT 'exists'::text, NULL::text, NULL::text, NULL::boolean, NULL::text, v_stored.admitted_at,
            v_stored.init, v_stored.deadline, v_stored.dispatch_grace, v_stored.dedup, v_stored.request_hash;
        RETURN;
    END IF;
    SELECT * INTO v_answer FROM {schema}.admit_answers WHERE call_id = p_call_id;
    IF FOUND AND v_answer.expires_at > v_now THEN
        RETURN QUERY SELECT 'answered'::text, v_answer.original_call_id, v_answer.state, v_answer.cached,
            v_answer.kind, v_answer.admitted_at, v_answer.init, v_answer.deadline, v_answer.dispatch_grace, NULL::text,
            v_answer.request_hash;
        RETURN;
    END IF;

    v_deadline := {schema}.lease_end(v_now, p_timeout);
    IF v_deadline IS NULL THEN
        RETURN QUERY SELECT 'timeout_beyond_time_range'::text, NULL::text, NULL::text, NULL::boolean, NULL::text,
            v_now, NULL::bytea, NULL::bigint, NULL::bigint, NULL::text, NULL::text;
        RETURN;
    END IF;

    v_intervals := p_quota_firsts;
    v_tolerances := p_quota_seconds;
    SELECT * INTO v_throttle FROM {schema}.throttling_rate(
        v_now, p_quota_kinds, p_quota_names, p_quota_keys, v_intervals, v_tolerances);
    IF FOUND THEN
        RETURN QUERY SELECT 'throttled'::text, NULL::text, NULL::text, NULL::boolean, v_throttle.r_quota,
            v_throttle.r_retry_after, NULL::bytea, NULL::bigint, NULL::bigint, NULL::text, NULL::text;
        RETURN;
    END IF;

    IF p_dedup IS NOT NULL THEN
        IF {schema}.lease_end(v_now, p_dedup_window) IS NULL THEN
            RETURN QUERY SELECT 'dedup_window_beyond_time_range'::text, NULL::text, NULL::text, NULL::boolean,
                NULL::text, v_now, NULL::bytea, NULL::bigint, NULL::bigint, NULL::text, NULL::text;
            RETURN;
        END IF;
        SELECT d.* INTO v_held FROM {schema}.dedup_records d
        WHERE d.name = p_dedup AND (d.expires_at IS NULL OR d.expires_at > v_now)
          AND (d.state <> 'IN_FLIGHT' OR EXISTS (SELECT FROM {schema}.calls c WHERE c.call_id = d.call_id));
        IF FOUND THEN
            v_kind := CASE WHEN v_held.request_hash = p_request_hash THEN 'attached' ELSE 'conflict' END;
            INSERT INTO {schema}.admit_answers (
                call_id, kind, original_call_id, state, cached, init, admitted_at, deadline, dispatch_grace,
                request_hash, expires_at
            ) VALUES (
                p_call_id, v_kind, v_held.call_id, v_held.state, v_held.cached, p_init, v_now, v_deadline,
                p_dispatch_grace, p_request_hash, v_deadline
            ) ON CONFLICT (call_id) DO UPDATE SET
                kind = EXCLUDED.kind, original_call_id = EXCLUDED.original_call_id, state = EXCLUDED.state,
                cached = EXCLUDED.cached, init = EXCLUDED.init, admitted_at = EXCLUDED.admitted_at,
                deadline = EXCLUDED.deadline,
                dispatch_grace = EXCLUDED.dispatch_grace, request_hash = EXCLUDED.request_hash,
                expires_at = EXCLUDED.expires_at;
            PERFORM {schema}.consume_rates(v_now, p_quota_kinds, p_quota_keys, v_intervals);
            RETURN QUERY SELECT v_kind, v_held.call_id, v_held.state, v_held.cached, NULL::text, NULL::bigint,
                NULL::bytea, NULL::bigint, NULL::bigint, NULL::text, NULL::text;
            RETURN;
        END IF;
    END IF;

    v_due := {schema}.lease_end(v_now, p_dispatch_grace);
    IF v_due IS NULL THEN
        RETURN QUERY SELECT 'beyond_time_range'::text, NULL::text, NULL::text, NULL::boolean, NULL::text, v_now,
            NULL::bytea, NULL::bigint, NULL::bigint, NULL::text, NULL::text;
        RETURN;
    END IF;
    FOR v_slot IN
        SELECT q.name, q.key, q.first FROM unnest(p_quota_kinds, p_quota_names, p_quota_keys, p_quota_firsts)
            WITH ORDINALITY AS q(kind, name, key, first, position)
        WHERE q.kind = 'slots' ORDER BY q.position
    LOOP
        DELETE FROM {schema}.quota_slots s WHERE s.key = v_slot.key AND NOT {schema}.holds_slot(s.call_id, v_now);
        SELECT count(*) INTO v_held_count FROM {schema}.quota_slots s WHERE s.key = v_slot.key;
        IF v_held_count >= v_slot.first THEN
            RETURN QUERY SELECT 'throttled'::text, NULL::text, NULL::text, NULL::boolean, v_slot.name, 0::bigint,
                NULL::bytea, NULL::bigint, NULL::bigint, NULL::text, NULL::text;
            RETURN;
        END IF;
    END LOOP;

    IF v_stored.call_id IS NOT NULL THEN
        PERFORM {schema}.purge_call(p_call_id);
    END IF;
    INSERT INTO {schema}.calls (
        call_id, op, init, forwarded_token, admitted_at, deadline, dispatch_grace, state, expires_at, span_id,
        tenant, scope, client_id, exchange_pattern, timeout_ms, encrypt_payloads, attempt_timeout,
        progress_interval, stop_grace, stream_idle, result_retention, caller_node, broadcast,
        group_limit_default, group_limit_groups, group_limit_values, dedup, request_hash, dedup_window, max_cached, sampled, trace_id
    ) VALUES (
        p_call_id, p_op, p_init, p_forwarded_token, v_now, v_deadline, p_dispatch_grace, 'ADMITTED', NULL, p_span_id,
        p_tenant, p_scope, p_client_id, p_exchange_pattern, p_timeout_ms, p_encrypt, p_attempt_timeout,
        p_progress_interval, p_stop_grace, p_stream_idle, p_result_retention, p_caller_node, p_broadcast,
        p_group_limit_default, p_group_limit_groups, p_group_limit_values, p_dedup, p_request_hash, p_dedup_window, p_max_cached, p_sampled, p_trace_id
    );
    INSERT INTO {schema}.call_branches (call_id, branch, state, current_attempt, retries, redeliveries)
    VALUES (p_call_id, '', 'ADMITTED', 1, 0, 0);
    IF p_dedup IS NOT NULL THEN
        INSERT INTO {schema}.dedup_records (name, call_id, request_hash, state, cached, admitted_at, expires_at)
        VALUES (p_dedup, p_call_id, p_request_hash, 'IN_FLIGHT', false, v_now, NULL)
        ON CONFLICT (name) DO UPDATE SET
            call_id = EXCLUDED.call_id, request_hash = EXCLUDED.request_hash, state = EXCLUDED.state,
            cached = EXCLUDED.cached, admitted_at = EXCLUDED.admitted_at, expires_at = EXCLUDED.expires_at,
            looked_at = nextval('{schema}.dedup_looks');
    END IF;
    INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('Dispatch', p_call_id, v_due)
    ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('CallDeadline', p_call_id, v_deadline)
    ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    PERFORM {schema}.consume_rates(v_now, p_quota_kinds, p_quota_keys, v_intervals);
    INSERT INTO {schema}.quota_slots (key, call_id, taken_at)
    SELECT q.key, p_call_id, v_now FROM unnest(p_quota_kinds, p_quota_keys) AS q(kind, key) WHERE q.kind = 'slots'
    ON CONFLICT (key, call_id) DO NOTHING;
    RETURN QUERY SELECT 'admitted'::text, NULL::text, NULL::text, NULL::boolean, NULL::text, v_now,
        NULL::bytea, v_deadline, NULL::bigint, NULL::text, NULL::text;
END
$$;

-- The record of a call as three kinds of rows read in one statement, so that they agree: a row for each branch,
-- one for each attempt dispatched and one for each attempt claimed.
CREATE OR REPLACE FUNCTION {schema}.call_record(p_call_id text)
RETURNS TABLE (
    r_init bytea, r_admitted_at bigint, r_deadline bigint, r_state text, r_dedup text, r_expires_at bigint,
    r_span_id text, r_forwarded_token bytea, r_branch text, r_branch_state text, r_current_attempt integer,
    r_retries integer, r_redeliveries integer, r_wait_until bigint,
    r_kind text, r_queued_group text, r_passed text[], r_attempt integer, r_group text, r_reg text, r_client text,
    r_session text, r_node text, r_labels text[], r_at1 bigint, r_at2 bigint, r_attempt_span text, r_ended bigint,
    r_label_values text[], r_collect text, r_position integer,
    r_cancel_at bigint,
    r_cancel_reason text,
    r_cancel_by text,
    r_progress_percent integer,
    r_progress_message text,
    r_progress_at bigint,
    r_out_code text,
    r_out_executed text,
    r_out_attempts integer,
    r_out_details bytea,
    r_dec_code text,
    r_dec_executed text,
    r_dec_attempts integer,
    r_dec_details bytea,
    r_pend_code text,
    r_pend_executed text,
    r_pend_attempts integer,
    r_pend_details bytea,
    r_bout_code text,
    r_bout_executed text,
    r_bout_attempts integer,
    r_bout_details bytea,
    r_bdec_code text,
    r_bdec_executed text,
    r_bdec_attempts integer,
    r_bdec_details bytea,
    r_bdec_payload bytea,
    r_retry_attempts integer[],
    r_retry_scheduled bigint[],
    r_retry_due bigint[],
    r_unc_at bigint,
    r_unc_code text,
    r_unc_executed text,
    r_unc_attempts integer,
    r_unc_details bytea,
    r_unc_group text,
    r_stop_reason text,
    r_stop_since bigint,
    r_aout_code text,
    r_aout_executed text,
    r_aout_attempts integer,
    r_aout_details bytea,
    r_redelivered boolean
)
LANGUAGE sql STABLE AS $$
    SELECT c.init, c.admitted_at, c.deadline, c.state, c.dedup, c.expires_at, c.span_id, c.forwarded_token,
           b.branch, b.state, b.current_attempt, b.retries, b.redeliveries, c.wait_until,
           'branch'::text, b.queued_group, b.passed_over, NULL::integer, NULL::text, NULL::text, NULL::text,
           NULL::text, NULL::text, NULL::text[], NULL::bigint, NULL::bigint, NULL::text, NULL::bigint, NULL::text[], c.collect, b.position,
           c.cancel_at,
           c.cancel_reason,
           c.cancel_by,
           c.progress_percent,
           c.progress_message,
           c.progress_at,
           (c.outcome).code,
           (c.outcome).executed,
           (c.outcome).attempts,
           (c.outcome).details,
           (c.decided).code,
           (c.decided).executed,
           (c.decided).attempts,
           (c.decided).details,
           (b.pending).code,
           (b.pending).executed,
           (b.pending).attempts,
           (b.pending).details,
           (b.outcome).code,
           (b.outcome).executed,
           (b.outcome).attempts,
           (b.outcome).details,
           (b.decided).code,
           (b.decided).executed,
           (b.decided).attempts,
           (b.decided).details,
           b.decided_payload,
           b.retry_attempts,
           b.retry_scheduled,
           b.retry_due_at,
           NULL::bigint,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::text,
           NULL::text,
           NULL::bigint,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::boolean
    FROM {schema}.calls c
    JOIN {schema}.call_branches b ON b.call_id = c.call_id
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
      AND NOT (b.branch = '' AND c.collect IS NOT NULL)
    UNION ALL
    SELECT c.init, c.admitted_at, c.deadline, c.state, c.dedup, c.expires_at, c.span_id, c.forwarded_token,
           d.branch, NULL, NULL, NULL, NULL, c.wait_until,
           'dispatched', NULL, NULL, d.attempt, NULL, NULL, NULL, NULL, NULL, NULL, d.queued_at, NULL, d.span_id, NULL, NULL, c.collect, 0,
           c.cancel_at,
           c.cancel_reason,
           c.cancel_by,
           c.progress_percent,
           c.progress_message,
           c.progress_at,
           (c.outcome).code,
           (c.outcome).executed,
           (c.outcome).attempts,
           (c.outcome).details,
           (c.decided).code,
           (c.decided).executed,
           (c.decided).attempts,
           (c.decided).details,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::bytea,
           NULL::integer[],
           NULL::bigint[],
           NULL::bigint[],
           d.unclaimed_at,
           (d.unclaimed_outcome).code,
           (d.unclaimed_outcome).executed,
           (d.unclaimed_outcome).attempts,
           (d.unclaimed_outcome).details,
           d.unclaimed_group,
           NULL::text,
           NULL::bigint,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::boolean
    FROM {schema}.calls c
    JOIN {schema}.dispatched_attempts d ON d.call_id = c.call_id
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
    UNION ALL
    SELECT c.init, c.admitted_at, c.deadline, c.state, c.dedup, c.expires_at, c.span_id, c.forwarded_token,
           a.branch, NULL, NULL, NULL, NULL, c.wait_until,
           'attempt', NULL, NULL, a.attempt, a.grp, a.reg_id, a.client_id, a.session_id, a.node_id, a.label_names,
           a.claimed_at, a.lease_expires_at, a.span_id, a.ended_at, a.label_values, c.collect, 0,
           c.cancel_at,
           c.cancel_reason,
           c.cancel_by,
           c.progress_percent,
           c.progress_message,
           c.progress_at,
           (c.outcome).code,
           (c.outcome).executed,
           (c.outcome).attempts,
           (c.outcome).details,
           (c.decided).code,
           (c.decided).executed,
           (c.decided).attempts,
           (c.decided).details,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::bytea,
           NULL::integer[],
           NULL::bigint[],
           NULL::bigint[],
           NULL::bigint,
           NULL::text,
           NULL::text,
           NULL::integer,
           NULL::bytea,
           NULL::text,
           a.stop_reason,
           a.stop_since,
           (a.outcome).code,
           (a.outcome).executed,
           (a.outcome).attempts,
           (a.outcome).details,
           a.redelivered
    FROM {schema}.calls c
    JOIN {schema}.attempts a ON a.call_id = c.call_id
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
    ORDER BY 15, 31, 9, 18
$$;

-- Moves an ADMITTED call to WAITING, or schedules a WAITING one again. A wait whose end and re-check are the
-- ones stored is the replay of an applied wait. A stale answer names the state the call is in, none where the
-- call is unknown or expired.
CREATE OR REPLACE FUNCTION {schema}.wait_call(p_call_id text, p_until bigint, p_due bigint)
RETURNS TABLE (
    r_tag text, r_made text, r_left text, r_deadline bigint, r_op text, r_pattern integer, r_admitted_at bigint,
    r_sampled boolean, r_trace_id text
)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_call {schema}.calls%ROWTYPE;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > v_now) FOR UPDATE;
    IF NOT FOUND OR v_call.state NOT IN ('ADMITTED', 'WAITING') THEN
        RETURN QUERY SELECT 'stale'::text, NULL::text, v_call.state, NULL::bigint, NULL::text, NULL::integer,
            NULL::bigint, NULL::boolean, NULL::text;
        RETURN;
    END IF;
    IF p_until > v_call.deadline THEN
        RETURN QUERY SELECT 'beyond_deadline'::text, NULL::text, NULL::text, v_call.deadline, NULL::text,
            NULL::integer, NULL::bigint, NULL::boolean, NULL::text;
        RETURN;
    END IF;
    IF v_call.state = 'WAITING' AND v_call.wait_until = p_until AND v_call.wait_due = p_due THEN
        RETURN QUERY SELECT 'applied'::text, 'replay'::text, v_call.state, NULL::bigint, v_call.op,
            v_call.exchange_pattern, v_call.admitted_at, v_call.sampled, v_call.trace_id;
        RETURN;
    END IF;
    UPDATE {schema}.calls SET state = 'WAITING', wait_until = p_until, wait_due = p_due WHERE call_id = p_call_id;
    UPDATE {schema}.call_branches SET state = 'WAITING' WHERE call_id = p_call_id AND branch = '';
    DELETE FROM {schema}.expiry WHERE kind = 'Dispatch' AND subject = p_call_id;
    INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('Wait', p_call_id, p_due)
    ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    IF v_call.state = 'ADMITTED' THEN
        PERFORM {schema}.publish_call_changed(p_call_id, 'WAITING');
    END IF;
    RETURN QUERY SELECT 'applied'::text, 'new'::text, v_call.state, NULL::bigint, v_call.op,
        v_call.exchange_pattern, v_call.admitted_at, v_call.sampled, v_call.trace_id;
END
$$;

-- Makes the waits of a batch, each entry its own step in the order sent, so that an entry sees what the entries
-- before it left. The answer of an entry is that of wait_call, after its position. The call rows are locked first,
-- in the order of their ids whatever the order sent, as progress_attempts does, so that a batch never waits for a
-- row while holding one a batch of another kind waits for; a row whose state refuses the wait is locked too,
-- because its state can only be read under the lock. An entry whose call had no row when the locks were taken is
-- answered as an unknown call without being looked for again: a row that appeared meanwhile would be locked in the
-- order sent, after the rows already held.
CREATE OR REPLACE FUNCTION {schema}.wait_calls(p_call_ids text[], p_untils bigint[], p_dues bigint[])
RETURNS TABLE (
    r_position integer, r_tag text, r_made text, r_left text, r_deadline bigint, r_op text, r_pattern integer,
    r_admitted_at bigint, r_sampled boolean, r_trace_id text
)
LANGUAGE plpgsql AS $$
DECLARE
    v_position integer;
    v_locked text[];
BEGIN
    SELECT coalesce(array_agg(l.call_id), '{}') INTO v_locked FROM (
        SELECT c.call_id FROM {schema}.calls c WHERE c.call_id = ANY (p_call_ids) ORDER BY c.call_id FOR UPDATE
    ) l;
    FOR v_position IN 1..cardinality(p_call_ids) LOOP
        IF p_call_ids[v_position] = ANY (v_locked) THEN
            RETURN QUERY SELECT v_position, w.* FROM {schema}.wait_call(
                p_call_ids[v_position], p_untils[v_position], p_dues[v_position]) w;
        ELSE
            RETURN QUERY SELECT v_position, 'stale'::text, NULL::text, NULL::text, NULL::bigint, NULL::text,
                NULL::integer, NULL::bigint, NULL::boolean, NULL::text;
        END IF;
    END LOOP;
END
$$;
