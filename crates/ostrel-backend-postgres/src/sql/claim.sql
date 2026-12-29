-- The claims a registration made, kept for the replay window so that a claim sent again is answered as the first
-- was. Reads treat a claim past its window as absent.
CREATE TABLE IF NOT EXISTS {schema}.claims (
    claim_id text PRIMARY KEY,
    request text NOT NULL,
    claimed_at bigint NOT NULL,
    lease_expires_at bigint NOT NULL,
    call_ids text[] NOT NULL,
    branches text[] NOT NULL,
    attempts integer[] NOT NULL,
    continuation text NOT NULL,
    passed_over boolean NOT NULL
);
-- The sweep of calls deletes the claims past the replay window, oldest first.
CREATE INDEX IF NOT EXISTS claims_by_time ON {schema}.claims (claimed_at);

-- How many attempts of an op run in a group: those whose lease has not passed and whose call has not ended.
CREATE OR REPLACE FUNCTION {schema}.group_running_attempts(p_op text, p_group text, p_now bigint) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT count(*) FROM {schema}.attempts a
    JOIN {schema}.calls c ON c.call_id = a.call_id
    WHERE a.op = p_op AND a.grp = p_group AND a.ended_at IS NULL AND a.lease_expires_at > p_now
      AND c.state <> 'COMPLETED' AND (c.expires_at IS NULL OR c.expires_at > p_now)
$$;

-- How many attempts of an op hold a lease in a group, read from the attempts alone: a Responder's choice reads it,
-- no limit does, so a call whose row is gone counts until its lease lapses.
CREATE OR REPLACE FUNCTION {schema}.group_leased_attempts(p_op text, p_group text, p_now bigint) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT count(*) FROM {schema}.attempts a
    WHERE a.op = p_op AND a.grp = p_group AND a.ended_at IS NULL AND a.lease_expires_at > p_now
$$;

-- The limit the policy of the call puts on a group: the group's own, else the default one, and none if the call names
-- neither.
CREATE OR REPLACE FUNCTION {schema}.group_limit_of(p_call {schema}.calls, p_group text) RETURNS bigint
LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE WHEN array_position(p_call.group_limit_groups, p_group) IS NULL THEN p_call.group_limit_default
                ELSE p_call.group_limit_values[array_position(p_call.group_limit_groups, p_group)] END
$$;

-- Whether the policy of the call leaves a group room for one more attempt of its op.
CREATE OR REPLACE FUNCTION {schema}.group_has_room(p_call {schema}.calls, p_group text, p_now bigint) RETURNS boolean
LANGUAGE plpgsql STABLE AS $$
DECLARE
    v_limit bigint := {schema}.group_limit_of(p_call, p_group);
BEGIN
    RETURN v_limit IS NULL OR {schema}.group_running_attempts(p_call.op, p_group, p_now) < v_limit;
END
$$;

-- Whether a claimer with these labels lacks one of the names and values a preference lists (a flat list).
CREATE OR REPLACE FUNCTION {schema}.lacks_preferred(p_wanted text[], p_names text[], p_values text[]) RETURNS boolean
LANGUAGE sql IMMUTABLE AS $$
    SELECT coalesce(p_wanted, '{}') <> '{}' AND EXISTS (
        SELECT FROM generate_series(1, cardinality(p_wanted), 2) AS wanted(i)
        WHERE NOT EXISTS (
            SELECT FROM unnest(p_names, p_values) AS own(name, value)
            WHERE own.name = p_wanted[wanted.i] AND own.value = p_wanted[wanted.i + 1]
        )
    )
$$;

-- What a claimed attempt hands its responder: its call's deadline and record, the span id of its dispatch and the
-- forwarded token, which a branch that ended has no use for.
CREATE OR REPLACE FUNCTION {schema}.invocation_row(p_call_id text, p_branch text, p_attempt integer)
RETURNS TABLE (r_call_id text, r_branch text, r_attempt integer, r_deadline bigint, r_init bytea, r_span text, r_token bytea)
LANGUAGE sql STABLE AS $$
    SELECT c.call_id, a.branch, a.attempt, c.deadline, c.init, a.span_id,
           CASE WHEN b.state = 'COMPLETED' THEN NULL ELSE c.forwarded_token END
    FROM {schema}.attempts a
    JOIN {schema}.calls c ON c.call_id = a.call_id
    JOIN {schema}.call_branches b ON b.call_id = a.call_id AND b.branch = a.branch
    WHERE a.call_id = p_call_id AND a.branch = p_branch AND a.attempt = p_attempt
$$;

-- Starts the attempt a queued invocation stands for, for a registration: the attempt's record, the watchdogs of
-- its lease and timers, and the call and branch running. The call row is locked by the caller.
CREATE OR REPLACE FUNCTION {schema}.start_attempt(
    p_call {schema}.calls, p_branch text, p_attempt integer, p_reg {schema}.registrations, p_node text,
    p_now bigint, p_lease bigint
) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_id text := p_call.call_id || '|' || p_branch || '|' || p_attempt;
    v_due bigint;
BEGIN
    INSERT INTO {schema}.attempts (
        call_id, branch, attempt, op, grp, reg_id, client_id, session_id, node_id, label_names, label_values,
        claimed_at, lease_expires_at, span_id
    )
    SELECT p_call.call_id, p_branch, p_attempt, p_call.op, p_reg.grp, p_reg.reg_id, p_reg.client_id,
           p_reg.session_id, p_node, p_reg.label_names, p_reg.label_values, p_now, p_lease, d.span_id
    FROM {schema}.dispatched_attempts d
    WHERE d.call_id = p_call.call_id AND d.branch = p_branch AND d.attempt = p_attempt;
    UPDATE {schema}.calls SET state = 'RUNNING' WHERE call_id = p_call.call_id;
    UPDATE {schema}.call_branches SET state = 'RUNNING', queued_group = NULL
    WHERE call_id = p_call.call_id AND branch = p_branch;
    INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('AttemptLease', v_id, p_lease)
    ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    v_due := {schema}.lease_end(p_now, p_call.attempt_timeout);
    IF v_due IS NOT NULL THEN
        INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('AttemptTimeout', v_id, v_due)
        ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    END IF;
    v_due := {schema}.lease_end(p_now, p_call.progress_interval);
    IF v_due IS NOT NULL THEN
        INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('Progress', v_id, v_due)
        ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    END IF;
    v_due := {schema}.lease_end(p_now, p_call.stream_idle);
    IF v_due IS NOT NULL THEN
        INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('StreamIdle', p_call.call_id, v_due)
        ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    END IF;
    PERFORM {schema}.publish_call_changed(p_call.call_id, 'RUNNING');
END
$$;

-- Locks the claim counters of the groups of a registration's ops, in the order of their hashes, so that claimers
-- of one group count its running attempts one at a time and its limit holds exactly.
CREATE OR REPLACE FUNCTION {schema}.lock_groups(p_ops text[], p_group text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_key bigint;
BEGIN
    FOR v_key IN
        SELECT DISTINCT hashtextextended('{schema}.group:' || served || ':' || p_group, 0) AS key
        FROM unnest(p_ops) AS served ORDER BY key
    LOOP
        PERFORM pg_advisory_xact_lock(v_key);
    END LOOP;
END
$$;

-- The oldest invocation of one queue of an op (p_queue: a group's own or the unassigned one) that a registration of
-- p_group may claim, read from after a position, passing over at most p_bound invocations of that queue: the stale
-- ones, whose call is gone or has moved on, are deleted where they are found. It locks no call row, so a claim that
-- only passes an invocation over keeps no one else from it; the claim that takes the head locks its call. r_reading
-- says why it stopped: open with a head, ended or bound. r_last_* is the last entry this call passed over, which is
-- where a continuation leaves the queue: never the head it found, which the claim may not take.
CREATE OR REPLACE FUNCTION {schema}.claim_scan(
    p_op text, p_queue text, p_group text, p_session text, p_names text[], p_values text[], p_now bigint,
    p_from_at bigint, p_from_id bigint, p_passed integer, p_bound integer
) RETURNS TABLE (
    r_inv_id bigint, r_at bigint, r_last_at bigint, r_last_id bigint, r_passed integer, r_reading text,
    r_kept boolean
)
LANGUAGE plpgsql AS $$
DECLARE
    v_row {schema}.invocations%ROWTYPE;
    v_call {schema}.calls%ROWTYPE;
    v_state text;
    v_current integer;
    v_from_at bigint := p_from_at;
    v_from_id bigint := p_from_id;
    v_last_at bigint;
    v_last_id bigint;
    v_passed integer := p_passed;
    v_kept boolean := false;
    v_allowed boolean;
    v_avoided boolean;
    v_deferred boolean;
    v_stale boolean;
    v_seen integer;
    v_min constant bigint := -9223372036854775807 - 1;
BEGIN
    LOOP
        v_seen := 0;
        FOR v_row IN
            SELECT * FROM {schema}.invocations i
            WHERE i.op = p_op AND i.grp = p_queue
              AND (i.enqueued_at, i.inv_id) > (coalesce(v_from_at, v_min), coalesce(v_from_id, v_min))
            ORDER BY i.enqueued_at, i.inv_id
            LIMIT 64
        LOOP
            v_seen := v_seen + 1;
            SELECT * INTO v_call FROM {schema}.calls WHERE call_id = v_row.call_id;
            v_stale := NOT FOUND;
            IF FOUND THEN
                SELECT b.state, b.current_attempt INTO v_state, v_current
                FROM {schema}.call_branches b WHERE b.call_id = v_row.call_id AND b.branch = v_row.branch;
                v_stale := v_state IS DISTINCT FROM 'QUEUED' OR v_current IS DISTINCT FROM v_row.attempt
                    OR (v_call.expires_at IS NOT NULL AND v_call.expires_at <= p_now);
                IF NOT v_stale THEN
                    v_allowed := v_row.allowed_groups IS NULL OR p_group = ANY (v_row.allowed_groups);
                    v_avoided := v_row.avoid_session = p_session AND p_now < v_row.enqueued_at + 1000000;
                    v_deferred := {schema}.lacks_preferred(v_row.prefer_labels, p_names, p_values)
                        AND p_now < v_row.enqueued_at + coalesce(v_row.prefer_wait, 0);
                    IF v_row.expires_at > p_now AND v_allowed AND NOT v_avoided AND NOT v_deferred
                        AND {schema}.group_has_room(v_call, p_group, p_now) THEN
                        RETURN QUERY SELECT v_row.inv_id, v_row.enqueued_at, v_last_at, v_last_id, v_passed,
                            'open'::text, v_kept;
                        RETURN;
                    END IF;
                    IF v_row.expires_at > p_now AND v_allowed AND (v_avoided OR v_deferred) THEN
                        v_kept := true;
                    END IF;
                END IF;
            END IF;
            IF v_passed >= p_bound THEN
                RETURN QUERY SELECT NULL::bigint, NULL::bigint, v_last_at, v_last_id, v_passed, 'bound'::text, v_kept;
                RETURN;
            END IF;
            IF v_stale THEN
                PERFORM FROM {schema}.invocations WHERE inv_id = v_row.inv_id FOR UPDATE SKIP LOCKED;
                IF FOUND THEN
                    DELETE FROM {schema}.invocations WHERE inv_id = v_row.inv_id;
                    DELETE FROM {schema}.expiry
                    WHERE kind = 'Queue' AND subject = v_row.call_id || '|' || v_row.branch || '|' || v_row.attempt;
                END IF;
            END IF;
            v_passed := v_passed + 1;
            v_from_at := v_row.enqueued_at;
            v_from_id := v_row.inv_id;
            v_last_at := v_row.enqueued_at;
            v_last_id := v_row.inv_id;
        END LOOP;
        EXIT WHEN v_seen < 64;
    END LOOP;
    RETURN QUERY SELECT NULL::bigint, NULL::bigint, v_last_at, v_last_id, v_passed, 'ended'::text, v_kept;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.claim_invocations(
    p_claim_id text, p_reg_id text, p_session text, p_node text, p_max integer, p_lease_ttl bigint,
    p_replay_window bigint, p_pass_bound integer, p_continuation text
) RETURNS TABLE (
    r_tag text, r_lease bigint, r_continuation text, r_passed boolean,
    r_call_id text, r_branch text, r_attempt integer, r_deadline bigint, r_init bytea, r_span text, r_token bytea
)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_lease bigint := {schema}.lease_end(v_now, p_lease_ttl);
    v_request text := concat_ws('|', p_reg_id, p_session, p_node, p_max, p_lease_ttl, coalesce(p_continuation, ''));
    v_earlier {schema}.claims%ROWTYPE;
    v_reg {schema}.registrations%ROWTYPE;
    v_cont jsonb;
    v_bad boolean := false;
    v_ops text[];
    v_probed text[];
    v_limited boolean;
    v_locked boolean := false;
    v_count integer;
    v_slots integer;
    v_i integer;
    v_op_at integer;
    v_queue text;
    v_row {schema}.invocations%ROWTYPE;
    v_call {schema}.calls%ROWTYPE;
    v_position jsonb;
    v_pos_at bigint[];
    v_pos_id bigint[];
    v_from_at bigint[];
    v_from_id bigint[];
    v_passed integer[];
    v_reading text[];
    v_head_id bigint[];
    v_head_at bigint[];
    v_kept boolean := false;
    v_claimed_calls text[] := '{}';
    v_claimed_branches text[] := '{}';
    v_claimed_attempts integer[] := '{}';
    v_next text := '';
    v_offer integer[];
    v_best integer;
    v_slot integer;
    v_head bigint;
    v_older integer;
    v_takeable boolean;
    v_gone boolean;
    v_state text;
    v_current integer;
    v_stopped boolean := false;
    v_q jsonb;
    v_op_q jsonb;
    v_scan record;
BEGIN
    IF v_lease IS NULL THEN
        RETURN QUERY SELECT 'beyond_time_range'::text, v_now, NULL::text, NULL::boolean, NULL::text, NULL::text,
            NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
        RETURN;
    END IF;
    IF coalesce(p_continuation, '') <> '' THEN
        BEGIN
            v_cont := p_continuation::jsonb;
        EXCEPTION WHEN invalid_text_representation THEN
            v_bad := true;
        END;
        v_bad := v_bad OR v_cont IS NULL OR jsonb_typeof(v_cont) <> 'object'
            OR (SELECT count(*) FROM jsonb_object_keys(v_cont)) <> 2
            OR v_cont->>'r' IS DISTINCT FROM p_reg_id OR jsonb_typeof(v_cont->'q') IS DISTINCT FROM 'object'
            OR EXISTS (
                SELECT FROM jsonb_each(v_cont->'q') AS o
                WHERE jsonb_typeof(o.value) <> 'object' OR EXISTS (
                    SELECT FROM jsonb_each(o.value) AS e
                    WHERE NOT (e.value = '"e"'::jsonb OR (
                        jsonb_typeof(e.value) = 'array' AND jsonb_array_length(e.value) = 2
                        AND jsonb_typeof(e.value->0) = 'string' AND jsonb_typeof(e.value->1) = 'string'
                        AND (e.value->>0) ~ '^[0-9]{1,18}$' AND (e.value->>1) ~ '^[0-9]{1,18}$'))
                )
            );
        IF v_bad THEN
            RETURN QUERY SELECT 'not_served'::text, NULL::bigint, NULL::text, NULL::boolean, NULL::text,
                NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
            RETURN;
        END IF;
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended('{schema}.claim:' || p_claim_id, 0));
    SELECT * INTO v_earlier FROM {schema}.claims WHERE claim_id = p_claim_id;
    IF FOUND AND v_now - v_earlier.claimed_at < p_replay_window THEN
        IF v_earlier.request <> v_request THEN
            RETURN QUERY SELECT 'reused'::text, NULL::bigint, NULL::text, NULL::boolean, NULL::text, NULL::text,
                NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
            RETURN;
        END IF;
        RETURN QUERY SELECT 'claimed'::text, v_earlier.lease_expires_at, v_earlier.continuation,
            v_earlier.passed_over, NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text,
            NULL::bytea
        WHERE cardinality(v_earlier.call_ids) = 0;
        RETURN QUERY SELECT 'claimed'::text, v_earlier.lease_expires_at, v_earlier.continuation,
            v_earlier.passed_over, i.r_call_id, i.r_branch, i.r_attempt, i.r_deadline, i.r_init, i.r_span, i.r_token
        FROM unnest(v_earlier.call_ids, v_earlier.branches, v_earlier.attempts) WITH ORDINALITY AS t(c, b, a, n)
        CROSS JOIN LATERAL {schema}.invocation_row(t.c, t.b, t.a) AS i
        ORDER BY t.n;
        RETURN;
    END IF;

    SELECT r.ops INTO v_probed FROM {schema}.registrations r WHERE r.reg_id = p_reg_id;
    SELECT EXISTS (
        SELECT FROM {schema}.calls c
        WHERE c.op = ANY (coalesce(v_probed, '{}')) AND c.state <> 'COMPLETED'
          AND (c.group_limit_default IS NOT NULL OR cardinality(c.group_limit_groups) > 0)
    ) INTO v_limited;
    SELECT * INTO v_reg FROM {schema}.registrations WHERE reg_id = p_reg_id FOR UPDATE;
    IF FOUND AND v_reg.session_id = p_session AND v_reg.expires_at > v_now THEN
        SELECT array_agg(o ORDER BY o) INTO v_ops FROM unnest(v_reg.ops) AS o;
        v_count := cardinality(v_ops);
        v_slots := v_count * 2;
        v_pos_at := array_fill(NULL::bigint, ARRAY[v_slots]);
        v_pos_id := array_fill(NULL::bigint, ARRAY[v_slots]);
        v_from_at := array_fill(NULL::bigint, ARRAY[v_slots]);
        v_from_id := array_fill(NULL::bigint, ARRAY[v_slots]);
        v_head_id := array_fill(NULL::bigint, ARRAY[v_slots]);
        v_head_at := array_fill(NULL::bigint, ARRAY[v_slots]);
        v_passed := array_fill(0, ARRAY[v_slots]);
        v_reading := array_fill('open'::text, ARRAY[v_slots]);
        IF v_cont IS NOT NULL THEN
            IF EXISTS (
                SELECT FROM jsonb_each(v_cont->'q') AS o, LATERAL jsonb_each(o.value) AS e
                WHERE NOT o.key = ANY (v_ops) OR e.key NOT IN (v_reg.grp, '*')
            ) THEN
                RETURN QUERY SELECT 'not_served'::text, NULL::bigint, NULL::text, NULL::boolean, NULL::text,
                    NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
                RETURN;
            END IF;
            FOR v_i IN 1 .. v_slots LOOP
                v_position := v_cont->'q'->v_ops[(v_i + 1) / 2]->(CASE v_i % 2 WHEN 1 THEN v_reg.grp ELSE '*' END);
                IF v_position = '"e"'::jsonb THEN
                    v_reading[v_i] := 'ended';
                ELSIF v_position IS NOT NULL THEN
                    v_pos_at[v_i] := (v_position->>0)::bigint;
                    v_pos_id[v_i] := (v_position->>1)::bigint;
                    v_from_at[v_i] := v_pos_at[v_i];
                    v_from_id[v_i] := v_pos_id[v_i];
                END IF;
            END LOOP;
        END IF;
        v_locked := v_limited OR NOT (v_reg.ops <@ coalesce(v_probed, '{}'));
        IF v_locked THEN
            PERFORM {schema}.lock_groups(v_ops, v_reg.grp);
        END IF;

        LOOP
            EXIT WHEN cardinality(v_claimed_calls) >= p_max;
            FOR v_i IN 1 .. v_slots LOOP
                CONTINUE WHEN v_head_id[v_i] IS NOT NULL OR v_reading[v_i] <> 'open';
                SELECT * INTO v_scan FROM {schema}.claim_scan(
                    v_ops[(v_i + 1) / 2], CASE v_i % 2 WHEN 1 THEN v_reg.grp ELSE '*' END, v_reg.grp, p_session,
                    v_reg.label_names, v_reg.label_values, v_now, v_from_at[v_i], v_from_id[v_i], v_passed[v_i],
                    p_pass_bound);
                IF v_scan.r_last_id IS NOT NULL THEN
                    v_pos_at[v_i] := v_scan.r_last_at;
                    v_pos_id[v_i] := v_scan.r_last_id;
                END IF;
                v_passed[v_i] := v_scan.r_passed;
                v_reading[v_i] := v_scan.r_reading;
                v_kept := v_kept OR v_scan.r_kept;
                IF v_scan.r_inv_id IS NOT NULL THEN
                    v_head_id[v_i] := v_scan.r_inv_id;
                    v_head_at[v_i] := v_scan.r_at;
                    v_from_at[v_i] := v_scan.r_at;
                    v_from_id[v_i] := v_scan.r_inv_id;
                END IF;
            END LOOP;

            v_offer := array_fill(NULL::integer, ARRAY[v_count]);
            FOR v_op_at IN 1 .. v_count LOOP
                v_older := v_op_at * 2 - 1;
                IF v_head_id[v_older] IS NULL
                    OR (v_head_id[v_op_at * 2] IS NOT NULL
                        AND (v_head_at[v_op_at * 2], v_head_id[v_op_at * 2])
                            < (v_head_at[v_older], v_head_id[v_older])) THEN
                    v_older := v_op_at * 2;
                END IF;
                IF v_head_id[v_older] IS NOT NULL THEN
                    v_offer[v_op_at] := v_older;
                END IF;
            END LOOP;
            EXIT WHEN NOT EXISTS (SELECT FROM unnest(v_offer) AS o WHERE o IS NOT NULL);

            LOOP
                EXIT WHEN cardinality(v_claimed_calls) >= p_max;
                v_best := NULL;
                FOR v_op_at IN 1 .. v_count LOOP
                    IF v_offer[v_op_at] IS NOT NULL AND (v_best IS NULL
                        OR (v_head_at[v_offer[v_op_at]], v_head_id[v_offer[v_op_at]])
                            < (v_head_at[v_offer[v_best]], v_head_id[v_offer[v_best]])) THEN
                        v_best := v_op_at;
                    END IF;
                END LOOP;
                EXIT WHEN v_best IS NULL;
                v_slot := v_offer[v_best];
                v_offer[v_best] := NULL;
                v_head := v_head_id[v_slot];
                v_head_id[v_slot] := NULL;
                SELECT * INTO v_row FROM {schema}.invocations WHERE inv_id = v_head;
                v_takeable := FOUND;
                v_gone := false;
                IF v_takeable THEN
                    SELECT * INTO v_call FROM {schema}.calls WHERE call_id = v_row.call_id;
                    v_takeable := (v_locked OR {schema}.group_limit_of(v_call, v_reg.grp) IS NULL)
                        AND {schema}.group_has_room(v_call, v_reg.grp, v_now);
                END IF;
                IF v_takeable THEN
                    SELECT * INTO v_call FROM {schema}.calls WHERE call_id = v_row.call_id FOR UPDATE SKIP LOCKED;
                    v_takeable := FOUND;
                END IF;
                IF v_takeable THEN
                    SELECT b.state, b.current_attempt INTO v_state, v_current
                    FROM {schema}.call_branches b WHERE b.call_id = v_row.call_id AND b.branch = v_row.branch;
                    v_gone := v_state IS DISTINCT FROM 'QUEUED' OR v_current IS DISTINCT FROM v_row.attempt
                        OR (v_call.expires_at IS NOT NULL AND v_call.expires_at <= v_now);
                    v_takeable := NOT v_gone;
                END IF;
                IF NOT v_takeable THEN
                    IF v_passed[v_slot] >= p_pass_bound THEN
                        v_reading[v_slot] := 'bound';
                        CONTINUE;
                    END IF;
                    IF v_gone THEN
                        DELETE FROM {schema}.invocations WHERE inv_id = v_row.inv_id;
                        DELETE FROM {schema}.expiry
                        WHERE kind = 'Queue' AND subject = v_row.call_id || '|' || v_row.branch || '|' || v_row.attempt;
                    END IF;
                    v_passed[v_slot] := v_passed[v_slot] + 1;
                    v_pos_at[v_slot] := v_head_at[v_slot];
                    v_pos_id[v_slot] := v_head;
                    CONTINUE;
                END IF;
                DELETE FROM {schema}.invocations WHERE inv_id = v_row.inv_id;
                DELETE FROM {schema}.expiry
                WHERE kind = 'Queue' AND subject = v_row.call_id || '|' || v_row.branch || '|' || v_row.attempt;
                PERFORM {schema}.start_attempt(v_call, v_row.branch, v_row.attempt, v_reg, p_node, v_now, v_lease);
                PERFORM {schema}.publish_enqueued(v_call.op, s.queued_group)
                FROM {schema}.call_branches s
                WHERE s.call_id = v_row.call_id AND s.branch <> v_row.branch AND s.state = 'QUEUED';
                v_claimed_calls := v_claimed_calls || v_row.call_id;
                v_claimed_branches := v_claimed_branches || v_row.branch;
                v_claimed_attempts := v_claimed_attempts || v_row.attempt;
                v_pos_at[v_slot] := v_head_at[v_slot];
                v_pos_id[v_slot] := v_row.inv_id;
            END LOOP;
        END LOOP;

        v_stopped := 'bound' = ANY (v_reading);
        IF v_stopped THEN
            v_q := '{}'::jsonb;
            FOR v_op_at IN 1 .. v_count LOOP
                v_op_q := '{}'::jsonb;
                FOR v_i IN v_op_at * 2 - 1 .. v_op_at * 2 LOOP
                    v_queue := CASE v_i % 2 WHEN 1 THEN v_reg.grp ELSE '*' END;
                    IF v_reading[v_i] = 'ended' THEN
                        v_op_q := v_op_q || jsonb_build_object(v_queue, 'e');
                    ELSIF v_pos_at[v_i] IS NOT NULL THEN
                        v_op_q := v_op_q
                            || jsonb_build_object(v_queue, jsonb_build_array(v_pos_at[v_i]::text, v_pos_id[v_i]::text));
                    END IF;
                END LOOP;
                IF v_op_q <> '{}'::jsonb THEN
                    v_q := v_q || jsonb_build_object(v_ops[v_op_at], v_op_q);
                END IF;
            END LOOP;
            v_next := jsonb_build_object('r', p_reg_id, 'q', v_q)::text;
        END IF;
        IF cardinality(v_claimed_calls) > 0 THEN
            UPDATE {schema}.registrations SET claimed = claimed + cardinality(v_claimed_calls) WHERE reg_id = p_reg_id;
        END IF;
    END IF;

    INSERT INTO {schema}.claims (
        claim_id, request, claimed_at, lease_expires_at, call_ids, branches, attempts, continuation, passed_over
    ) VALUES (
        p_claim_id, v_request, v_now, v_lease, v_claimed_calls, v_claimed_branches, v_claimed_attempts, v_next, v_kept
    ) ON CONFLICT (claim_id) DO UPDATE SET
        request = EXCLUDED.request, claimed_at = EXCLUDED.claimed_at, lease_expires_at = EXCLUDED.lease_expires_at,
        call_ids = EXCLUDED.call_ids, branches = EXCLUDED.branches, attempts = EXCLUDED.attempts,
        continuation = EXCLUDED.continuation, passed_over = EXCLUDED.passed_over;
    RETURN QUERY SELECT 'claimed'::text, v_lease, v_next, v_kept, NULL::text, NULL::text, NULL::integer,
        NULL::bigint, NULL::bytea, NULL::text, NULL::bytea
    WHERE cardinality(v_claimed_calls) = 0;
    RETURN QUERY SELECT 'claimed'::text, v_lease, v_next, v_kept, i.r_call_id, i.r_branch, i.r_attempt, i.r_deadline,
        i.r_init, i.r_span, i.r_token
    FROM unnest(v_claimed_calls, v_claimed_branches, v_claimed_attempts) WITH ORDINALITY AS t(c, b, a, n)
    CROSS JOIN LATERAL {schema}.invocation_row(t.c, t.b, t.a) AS i
    ORDER BY t.n;
END
$$;

-- The dispatch of a unicast call to the queue of one group and the claim of it for one registration, in one step:
-- the call is only queued when the claim would not have been the next the registration took.
CREATE OR REPLACE FUNCTION {schema}.dispatch_and_claim(
    p_call_id text, p_group text, p_attempt integer, p_queue_expires_at bigint, p_avoid text, p_span text,
    p_labels text[], p_wait bigint, p_claim_id text, p_reg_id text, p_session text, p_node text,
    p_lease_ttl bigint, p_replay_window bigint, p_pass_bound integer
) RETURNS TABLE (
    r_tag text, r_because text, r_kind text, r_made text, r_left text, r_entered text, r_op text, r_pattern integer,
    r_admitted_at bigint, r_sampled boolean, r_trace_id text, r_lease bigint, r_detail text,
    r_call_id text, r_branch text, r_attempt integer, r_deadline bigint, r_init bytea, r_span text, r_token bytea
)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_lease bigint := {schema}.lease_end(v_now, p_lease_ttl);
    v_request text := concat_ws('|', 'dispatch_and_claim', p_call_id, p_reg_id, p_session, p_node, p_lease_ttl);
    v_earlier {schema}.claims%ROWTYPE;
    v_reg {schema}.registrations%ROWTYPE;
    v_call {schema}.calls%ROWTYPE;
    v_unicast {schema}.call_branches%ROWTYPE;
    v_left text;
    v_because text := NULL;
    v_op_served text;
    v_queue text;
    v_scan record;
BEGIN
    IF v_lease IS NULL THEN
        RETURN QUERY SELECT 'beyond_time_range'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::text,
            NULL::text, NULL::integer, v_now, NULL::boolean, NULL::text, NULL::bigint, NULL::text, NULL::text,
            NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
        RETURN;
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended('{schema}.claim:' || p_claim_id, 0));
    SELECT * INTO v_earlier FROM {schema}.claims WHERE claim_id = p_claim_id;
    IF FOUND AND v_now - v_earlier.claimed_at < p_replay_window THEN
        IF v_earlier.request <> v_request THEN
            RETURN QUERY SELECT 'reused'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::text,
                NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text, NULL::bigint, NULL::text,
                NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
            RETURN;
        END IF;
        SELECT * INTO v_call FROM {schema}.calls
        WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > v_now);
        IF NOT FOUND THEN
            RETURN QUERY SELECT 'dispatched'::text, 'call_not_admitted'::text, 'stale'::text, NULL::text,
                NULL::text, NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text,
                NULL::bigint, NULL::text, NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea,
                NULL::text, NULL::bytea;
            RETURN;
        END IF;
        RETURN QUERY SELECT 'claimed'::text, NULL::text, NULL::text, 'replay'::text, v_call.state, v_call.state,
            v_call.op, v_call.exchange_pattern, v_call.admitted_at, v_call.sampled, v_call.trace_id,
            v_earlier.lease_expires_at, NULL::text, i.r_call_id, i.r_branch, i.r_attempt, i.r_deadline, i.r_init,
            i.r_span, i.r_token
        FROM {schema}.invocation_row(v_earlier.call_ids[1], v_earlier.branches[1], v_earlier.attempts[1]) AS i;
        RETURN;
    END IF;

    SELECT * INTO v_reg FROM {schema}.registrations WHERE reg_id = p_reg_id FOR UPDATE;
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > v_now) FOR UPDATE;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'dispatched'::text, 'call_not_admitted'::text, 'stale'::text, NULL::text, NULL::text,
            NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text, NULL::bigint,
            NULL::text, NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
        RETURN;
    END IF;
    IF {schema}.group_limit_of(v_call, p_group) IS NOT NULL THEN
        PERFORM {schema}.lock_groups(ARRAY[v_call.op], p_group);
    END IF;
    SELECT * INTO v_unicast FROM {schema}.call_branches WHERE call_id = p_call_id AND branch = '';
    IF NOT FOUND OR v_now >= v_call.deadline THEN
        RETURN QUERY SELECT 'dispatched'::text, 'call_not_admitted'::text, 'stale'::text, NULL::text, NULL::text,
            NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text, NULL::bigint,
            NULL::text, NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
        RETURN;
    END IF;
    IF v_call.broadcast THEN
        RETURN QUERY SELECT 'invalid'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::text,
            NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text, NULL::bigint,
            'call ' || p_call_id || ' is a Broadcast: it takes a Broadcast target or one of its branches',
            NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
        RETURN;
    END IF;
    IF v_unicast.state = 'BACKOFF' AND coalesce(v_unicast.retry_due, 0) > v_now THEN
        RETURN QUERY SELECT 'dispatched'::text, 'call_not_admitted'::text, 'stale'::text, NULL::text, NULL::text,
            NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text, NULL::bigint,
            NULL::text, NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
        RETURN;
    END IF;
    IF v_reg.reg_id IS NOT NULL THEN
        IF v_reg.grp <> p_group THEN
            RETURN QUERY SELECT 'invalid'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::text,
                NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text, NULL::bigint,
                'registration ' || p_reg_id || ' is of group ' || v_reg.grp || ', and call ' || p_call_id
                    || ' is dispatched to group ' || p_group,
                NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
            RETURN;
        END IF;
        IF NOT v_call.op = ANY (v_reg.ops) THEN
            RETURN QUERY SELECT 'invalid'::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::text,
                NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text, NULL::bigint,
                'registration ' || p_reg_id || ' does not serve op ' || v_call.op || ' of call ' || p_call_id,
                NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
            RETURN;
        END IF;
    END IF;
    v_left := v_call.state;
    IF v_left NOT IN ('ADMITTED', 'WAITING')
        AND NOT (v_left = 'BACKOFF' AND v_unicast.current_attempt = p_attempt) THEN
        RETURN QUERY SELECT 'dispatched'::text, 'call_not_admitted'::text, 'stale'::text, NULL::text, NULL::text,
            NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::boolean, NULL::text, NULL::bigint,
            NULL::text, NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
        RETURN;
    END IF;

    IF v_left <> 'ADMITTED' THEN
        v_because := 'call_not_admitted';
    ELSIF v_reg.reg_id IS NULL OR v_reg.session_id <> p_session OR v_reg.expires_at <= v_now THEN
        v_because := 'registration_not_live';
    ELSIF v_reg.advertised_credits - v_reg.claimed <= 0 THEN
        v_because := 'no_credits';
    ELSIF NOT {schema}.group_has_room(v_call, p_group, v_now) THEN
        v_because := 'group_at_limit';
    ELSIF p_queue_expires_at <= v_now THEN
        v_because := 'queue_expired';
    ELSIF p_avoid = p_session
        OR ({schema}.lacks_preferred(p_labels, v_reg.label_names, v_reg.label_values) AND p_wait > 0) THEN
        v_because := 'kept_from_the_registration';
    ELSE
        FOR v_op_served IN SELECT o FROM unnest(v_reg.ops) AS o ORDER BY o LOOP
            FOREACH v_queue IN ARRAY ARRAY[p_group, '*'] LOOP
                SELECT * INTO v_scan FROM {schema}.claim_scan(
                    v_op_served, v_queue, p_group, p_session, v_reg.label_names, v_reg.label_values, v_now,
                    NULL, NULL, 0, p_pass_bound);
                IF v_scan.r_inv_id IS NOT NULL OR v_scan.r_reading = 'bound' THEN
                    v_because := 'older_invocation_waits';
                    EXIT;
                END IF;
            END LOOP;
            EXIT WHEN v_because IS NOT NULL;
        END LOOP;
    END IF;

    PERFORM {schema}.leave_for_dispatch(p_call_id, p_labels, p_wait);
    IF v_because IS NOT NULL THEN
        PERFORM {schema}.enqueue_invocation(v_call, '', p_group, p_attempt, p_queue_expires_at, v_now, p_avoid,
            NULL, p_span, p_labels, p_wait);
        UPDATE {schema}.calls SET state = 'QUEUED' WHERE call_id = p_call_id;
        PERFORM {schema}.publish_call_changed(p_call_id, 'QUEUED');
        RETURN QUERY SELECT 'dispatched'::text, v_because, 'applied'::text, 'new'::text, v_left, 'QUEUED'::text,
            v_call.op, v_call.exchange_pattern, v_call.admitted_at, v_call.sampled, v_call.trace_id, NULL::bigint,
            NULL::text, NULL::text, NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
        RETURN;
    END IF;

    INSERT INTO {schema}.dispatched_attempts (call_id, branch, attempt, span_id, queued_at)
    VALUES (p_call_id, '', p_attempt, p_span, v_now)
    ON CONFLICT (call_id, branch, attempt) DO UPDATE SET span_id = EXCLUDED.span_id, queued_at = EXCLUDED.queued_at;
    UPDATE {schema}.call_branches SET current_attempt = p_attempt, passed_over = '{}'
    WHERE call_id = p_call_id AND branch = '';
    PERFORM {schema}.start_attempt(v_call, '', p_attempt, v_reg, p_node, v_now, v_lease);
    UPDATE {schema}.registrations SET claimed = claimed + 1 WHERE reg_id = p_reg_id;
    INSERT INTO {schema}.claims (
        claim_id, request, claimed_at, lease_expires_at, call_ids, branches, attempts, continuation, passed_over
    ) VALUES (p_claim_id, v_request, v_now, v_lease, ARRAY[p_call_id], ARRAY[''], ARRAY[p_attempt], '', false)
    ON CONFLICT (claim_id) DO UPDATE SET
        request = EXCLUDED.request, claimed_at = EXCLUDED.claimed_at, lease_expires_at = EXCLUDED.lease_expires_at,
        call_ids = EXCLUDED.call_ids, branches = EXCLUDED.branches, attempts = EXCLUDED.attempts,
        continuation = EXCLUDED.continuation, passed_over = EXCLUDED.passed_over;
    RETURN QUERY SELECT 'claimed'::text, NULL::text, NULL::text, 'new'::text, v_left, 'RUNNING'::text, v_call.op,
        v_call.exchange_pattern, v_call.admitted_at, v_call.sampled, v_call.trace_id, v_lease, NULL::text,
        i.r_call_id, i.r_branch, i.r_attempt, i.r_deadline, i.r_init, i.r_span, i.r_token
    FROM {schema}.invocation_row(p_call_id, '', p_attempt) AS i;
END
$$;
