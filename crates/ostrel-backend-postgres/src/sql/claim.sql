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

-- How many attempts of an op run in a group: those whose lease has not passed and whose call has not ended.
CREATE OR REPLACE FUNCTION {schema}.group_running_attempts(p_op text, p_group text, p_now bigint) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT count(*) FROM {schema}.attempts a
    JOIN {schema}.calls c ON c.call_id = a.call_id
    WHERE a.op = p_op AND a.grp = p_group AND a.ended_at IS NULL AND a.lease_expires_at > p_now
      AND c.state <> 'COMPLETED' AND (c.expires_at IS NULL OR c.expires_at > p_now)
$$;

-- Whether the policy of the call leaves a group room for one more attempt of its op: the group's own limit, else
-- the default one, and none at all if the call names neither.
CREATE OR REPLACE FUNCTION {schema}.group_has_room(p_call {schema}.calls, p_group text, p_now bigint) RETURNS boolean
LANGUAGE plpgsql STABLE AS $$
DECLARE
    v_index integer := array_position(p_call.group_limit_groups, p_group);
    v_limit bigint;
BEGIN
    v_limit := CASE WHEN v_index IS NULL THEN p_call.group_limit_default ELSE p_call.group_limit_values[v_index] END;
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
    PERFORM {schema}.publish_event('calls', jsonb_build_object('call_id', p_call.call_id, 'state', 'RUNNING')::text);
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
    v_count integer;
    v_i integer;
    v_row {schema}.invocations%ROWTYPE;
    v_call {schema}.calls%ROWTYPE;
    v_branch_state text;
    v_current integer;
    v_position jsonb;
    v_pos_at bigint[];
    v_pos_id bigint[];
    v_passed integer[];
    v_reading text[];
    v_head_id bigint[];
    v_head_at bigint[];
    v_kept boolean := false;
    v_claimed_calls text[] := '{}';
    v_claimed_branches text[] := '{}';
    v_claimed_attempts integer[] := '{}';
    v_next text := '';
    v_best integer;
    v_took boolean;
    v_found boolean;
    v_stopped boolean := false;
    v_q jsonb;
    v_name text;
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
                SELECT FROM jsonb_each(v_cont->'q') AS e
                WHERE NOT (e.value = '"e"'::jsonb OR (
                    jsonb_typeof(e.value) = 'array' AND jsonb_array_length(e.value) = 2
                    AND jsonb_typeof(e.value->0) = 'string' AND jsonb_typeof(e.value->1) = 'string'
                    AND (e.value->>0) ~ '^[0-9]+$' AND (e.value->>1) ~ '^[0-9]+$'))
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

    SELECT * INTO v_reg FROM {schema}.registrations WHERE reg_id = p_reg_id FOR UPDATE;
    IF FOUND AND v_reg.session_id = p_session AND v_reg.expires_at > v_now THEN
        SELECT array_agg(o ORDER BY o) INTO v_ops FROM unnest(v_reg.ops) AS o;
        v_count := cardinality(v_ops);
        v_pos_at := array_fill(NULL::bigint, ARRAY[v_count]);
        v_pos_id := array_fill(NULL::bigint, ARRAY[v_count]);
        v_head_id := array_fill(NULL::bigint, ARRAY[v_count]);
        v_head_at := array_fill(NULL::bigint, ARRAY[v_count]);
        v_passed := array_fill(0, ARRAY[v_count]);
        v_reading := array_fill('open'::text, ARRAY[v_count]);
        IF v_cont IS NOT NULL THEN
            FOR v_name IN SELECT jsonb_object_keys(v_cont->'q') LOOP
                IF NOT v_name = ANY (v_ops) THEN
                    RETURN QUERY SELECT 'not_served'::text, NULL::bigint, NULL::text, NULL::boolean, NULL::text,
                        NULL::text, NULL::integer, NULL::bigint, NULL::bytea, NULL::text, NULL::bytea;
                    RETURN;
                END IF;
            END LOOP;
            FOR v_i IN 1 .. v_count LOOP
                v_position := v_cont->'q'->v_ops[v_i];
                IF v_position = '"e"'::jsonb THEN
                    v_reading[v_i] := 'ended';
                ELSIF v_position IS NOT NULL THEN
                    v_pos_at[v_i] := (v_position->>0)::bigint;
                    v_pos_id[v_i] := (v_position->>1)::bigint;
                END IF;
            END LOOP;
        END IF;
        PERFORM {schema}.lock_groups(v_ops, v_reg.grp);

        LOOP
            EXIT WHEN cardinality(v_claimed_calls) >= p_max;
            v_found := false;
            FOR v_i IN 1 .. v_count LOOP
                CONTINUE WHEN v_head_id[v_i] IS NOT NULL OR v_reading[v_i] <> 'open';
                FOR v_row IN
                    SELECT * FROM {schema}.invocations i
                    WHERE i.op = v_ops[v_i] AND i.grp IN (v_reg.grp, '*')
                      AND (v_pos_at[v_i] IS NULL OR (i.enqueued_at, i.inv_id) > (v_pos_at[v_i], v_pos_id[v_i]))
                    ORDER BY i.enqueued_at, i.inv_id
                LOOP
                    IF v_passed[v_i] >= p_pass_bound THEN
                        v_reading[v_i] := 'bound';
                        EXIT;
                    END IF;
                    SELECT * INTO v_call FROM {schema}.calls WHERE call_id = v_row.call_id FOR UPDATE SKIP LOCKED;
                    IF NOT FOUND THEN
                        v_passed[v_i] := v_passed[v_i] + 1;
                        v_pos_at[v_i] := v_row.enqueued_at;
                        v_pos_id[v_i] := v_row.inv_id;
                        CONTINUE;
                    END IF;
                    SELECT b.state, b.current_attempt INTO v_branch_state, v_current
                    FROM {schema}.call_branches b WHERE b.call_id = v_row.call_id AND b.branch = v_row.branch;
                    IF v_branch_state IS DISTINCT FROM 'QUEUED' OR v_current IS DISTINCT FROM v_row.attempt
                        OR (v_call.expires_at IS NOT NULL AND v_call.expires_at <= v_now) THEN
                        DELETE FROM {schema}.invocations WHERE inv_id = v_row.inv_id;
                        DELETE FROM {schema}.expiry
                        WHERE kind = 'Queue'
                          AND subject = v_row.call_id || '|' || v_row.branch || '|' || v_row.attempt;
                        v_passed[v_i] := v_passed[v_i] + 1;
                        v_pos_at[v_i] := v_row.enqueued_at;
                        v_pos_id[v_i] := v_row.inv_id;
                        CONTINUE;
                    END IF;
                    IF v_row.expires_at > v_now
                        AND (v_row.allowed_groups IS NULL OR v_reg.grp = ANY (v_row.allowed_groups))
                        AND NOT ({schema}.lacks_preferred(v_row.prefer_labels, v_reg.label_names, v_reg.label_values)
                                 AND v_now < v_row.enqueued_at + coalesce(v_row.prefer_wait, 0))
                        AND NOT (v_row.avoid_session = p_session AND v_now < v_row.enqueued_at + 1000000)
                        AND {schema}.group_has_room(v_call, v_reg.grp, v_now) THEN
                        v_head_id[v_i] := v_row.inv_id;
                        v_head_at[v_i] := v_row.enqueued_at;
                        v_pos_at[v_i] := v_row.enqueued_at;
                        v_pos_id[v_i] := v_row.inv_id;
                        v_found := true;
                        EXIT;
                    END IF;
                    IF v_row.expires_at > v_now
                        AND (v_row.allowed_groups IS NULL OR v_reg.grp = ANY (v_row.allowed_groups))
                        AND ((v_row.avoid_session = p_session AND v_now < v_row.enqueued_at + 1000000)
                             OR ({schema}.lacks_preferred(v_row.prefer_labels, v_reg.label_names, v_reg.label_values)
                                 AND v_now < v_row.enqueued_at + coalesce(v_row.prefer_wait, 0))) THEN
                        v_kept := true;
                    END IF;
                    v_passed[v_i] := v_passed[v_i] + 1;
                    v_pos_at[v_i] := v_row.enqueued_at;
                    v_pos_id[v_i] := v_row.inv_id;
                END LOOP;
                IF v_head_id[v_i] IS NULL AND v_reading[v_i] = 'open' THEN
                    v_reading[v_i] := 'ended';
                END IF;
            END LOOP;
            v_took := false;
            LOOP
                EXIT WHEN cardinality(v_claimed_calls) >= p_max;
                v_best := NULL;
                FOR v_i IN 1 .. v_count LOOP
                    IF v_head_id[v_i] IS NOT NULL AND (v_best IS NULL
                        OR (v_head_at[v_i], v_head_id[v_i]) < (v_head_at[v_best], v_head_id[v_best])) THEN
                        v_best := v_i;
                    END IF;
                END LOOP;
                EXIT WHEN v_best IS NULL;
                SELECT * INTO v_row FROM {schema}.invocations WHERE inv_id = v_head_id[v_best];
                SELECT * INTO v_call FROM {schema}.calls WHERE call_id = v_row.call_id;
                v_head_id[v_best] := NULL;
                IF NOT {schema}.group_has_room(v_call, v_reg.grp, v_now) THEN
                    v_passed[v_best] := v_passed[v_best] + 1;
                    CONTINUE;
                END IF;
                DELETE FROM {schema}.invocations WHERE inv_id = v_row.inv_id;
                DELETE FROM {schema}.expiry
                WHERE kind = 'Queue' AND subject = v_row.call_id || '|' || v_row.branch || '|' || v_row.attempt;
                PERFORM {schema}.start_attempt(v_call, v_row.branch, v_row.attempt, v_reg, p_node, v_now, v_lease);
                v_claimed_calls := v_claimed_calls || v_row.call_id;
                v_claimed_branches := v_claimed_branches || v_row.branch;
                v_claimed_attempts := v_claimed_attempts || v_row.attempt;
                v_took := true;
            END LOOP;
            EXIT WHEN NOT v_found AND NOT v_took;
        END LOOP;

        v_stopped := 'bound' = ANY (v_reading);
        IF v_stopped THEN
            v_q := '{}'::jsonb;
            FOR v_i IN 1 .. v_count LOOP
                IF v_reading[v_i] = 'ended' THEN
                    v_q := v_q || jsonb_build_object(v_ops[v_i], 'e');
                ELSIF v_pos_at[v_i] IS NOT NULL THEN
                    v_q := v_q || jsonb_build_object(v_ops[v_i], jsonb_build_array(v_pos_at[v_i]::text, v_pos_id[v_i]::text));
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
