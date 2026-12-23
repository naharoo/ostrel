CREATE TABLE IF NOT EXISTS {schema}.registrations (
    reg_id text PRIMARY KEY,
    client_id text NOT NULL,
    session_id text NOT NULL,
    node_id text NOT NULL,
    grp text NOT NULL,
    ops text[] NOT NULL,
    capacity bigint NOT NULL,
    advertised_credits bigint NOT NULL,
    claimed bigint NOT NULL,
    label_names text[] NOT NULL,
    label_values text[] NOT NULL,
    lease_ttl bigint NOT NULL,
    sdk text,
    expires_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS registrations_by_expiry ON {schema}.registrations (expires_at);

CREATE TABLE IF NOT EXISTS {schema}.registration_ops (
    op text NOT NULL,
    reg_id text NOT NULL,
    PRIMARY KEY (op, reg_id)
);
CREATE INDEX IF NOT EXISTS registration_ops_by_reg ON {schema}.registration_ops (reg_id);

-- Attempts do not exist until dispatch does: a later layout part replaces this with the count the group's leases give.
CREATE OR REPLACE FUNCTION {schema}.group_running_attempts(p_op text, p_group text, p_now bigint) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT 0::bigint
$$;

CREATE OR REPLACE FUNCTION {schema}.register(
    p_reg_id text, p_client_id text, p_session_id text, p_node_id text, p_group text, p_ops text[],
    p_capacity bigint, p_label_names text[], p_label_values text[], p_lease_ttl bigint, p_sdk text
) RETURNS TABLE (r_outcome text, r_now bigint)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_end bigint := {schema}.lease_end(v_now, p_lease_ttl);
    v_stored {schema}.registrations%ROWTYPE;
    v_credits bigint := p_capacity;
    v_claimed bigint := 0;
BEGIN
    IF v_end IS NULL THEN
        RETURN QUERY SELECT 'beyond_time_range'::text, v_now;
        RETURN;
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended('{schema}.reg:' || p_reg_id, 0));
    PERFORM {schema}.lock_ops(p_ops, false);
    SELECT * INTO v_stored FROM {schema}.registrations WHERE reg_id = p_reg_id FOR UPDATE;
    IF FOUND AND v_stored.expires_at > v_now THEN
        IF v_stored.client_id <> p_client_id THEN
            RETURN QUERY SELECT 'other_owner'::text, v_now;
            RETURN;
        END IF;
        IF v_stored.grp <> p_group OR v_stored.ops <> p_ops THEN
            RETURN QUERY SELECT 'redefined'::text, v_now;
            RETURN;
        END IF;
        v_credits := v_stored.advertised_credits;
        v_claimed := v_stored.claimed;
    END IF;
    INSERT INTO {schema}.registrations (
        reg_id, client_id, session_id, node_id, grp, ops, capacity, advertised_credits, claimed,
        label_names, label_values, lease_ttl, sdk, expires_at
    ) VALUES (
        p_reg_id, p_client_id, p_session_id, p_node_id, p_group, p_ops, p_capacity, v_credits, v_claimed,
        p_label_names, p_label_values, p_lease_ttl, p_sdk, v_end
    ) ON CONFLICT (reg_id) DO UPDATE SET
        client_id = EXCLUDED.client_id, session_id = EXCLUDED.session_id, node_id = EXCLUDED.node_id,
        grp = EXCLUDED.grp, ops = EXCLUDED.ops, capacity = EXCLUDED.capacity,
        advertised_credits = EXCLUDED.advertised_credits, claimed = EXCLUDED.claimed,
        label_names = EXCLUDED.label_names, label_values = EXCLUDED.label_values,
        lease_ttl = EXCLUDED.lease_ttl, sdk = EXCLUDED.sdk, expires_at = EXCLUDED.expires_at;
    DELETE FROM {schema}.registration_ops WHERE reg_id = p_reg_id;
    INSERT INTO {schema}.registration_ops (op, reg_id) SELECT served, p_reg_id FROM unnest(p_ops) AS served;
    PERFORM {schema}.publish_event('membership', jsonb_build_object('event', 'MembershipChanged', 'op', served)::text)
    FROM unnest(p_ops) AS served;
    RETURN QUERY SELECT 'registered'::text, v_now;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.renew(p_session_id text, p_reg_ids text[], p_credits bigint[])
RETURNS TABLE (r_index integer, r_state text, r_expires_at bigint, r_lease_ttl bigint)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_ttl bigint;
BEGIN
    PERFORM 1 FROM {schema}.registrations
    WHERE reg_id = ANY (p_reg_ids) AND session_id = p_session_id AND expires_at > v_now
    ORDER BY reg_id FOR UPDATE;
    SELECT r.lease_ttl INTO v_ttl
    FROM {schema}.registrations r
    WHERE r.reg_id = ANY (p_reg_ids) AND r.session_id = p_session_id AND r.expires_at > v_now
      AND {schema}.lease_end(v_now, r.lease_ttl) IS NULL
    ORDER BY r.reg_id LIMIT 1;
    IF FOUND THEN
        RETURN QUERY SELECT 0, 'beyond_time_range'::text, v_now, v_ttl;
        RETURN;
    END IF;
    RETURN QUERY
    WITH asked AS (
        SELECT a.reg_id, a.credits, a.position
        FROM unnest(p_reg_ids, p_credits) WITH ORDINALITY AS a(reg_id, credits, position)
    ), last_ask AS (
        SELECT DISTINCT ON (reg_id) reg_id, credits FROM asked ORDER BY reg_id, position DESC
    ), renewed AS (
        UPDATE {schema}.registrations r
        SET advertised_credits = last_ask.credits, claimed = 0, expires_at = {schema}.lease_end(v_now, r.lease_ttl)
        FROM last_ask
        WHERE r.reg_id = last_ask.reg_id AND r.session_id = p_session_id AND r.expires_at > v_now
        RETURNING r.reg_id, r.expires_at
    )
    SELECT asked.position::integer, CASE WHEN renewed.reg_id IS NULL THEN 'gone' ELSE 'ok' END, renewed.expires_at, NULL::bigint
    FROM asked LEFT JOIN renewed ON renewed.reg_id = asked.reg_id
    ORDER BY asked.position;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.deregister(p_reg_id text) RETURNS text
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_stored {schema}.registrations%ROWTYPE;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended('{schema}.reg:' || p_reg_id, 0));
    DELETE FROM {schema}.registrations WHERE reg_id = p_reg_id RETURNING * INTO v_stored;
    IF NOT FOUND THEN
        RETURN 'absent';
    END IF;
    DELETE FROM {schema}.registration_ops WHERE reg_id = p_reg_id;
    IF v_stored.expires_at > v_now THEN
        PERFORM {schema}.publish_event('membership', jsonb_build_object('event', 'MembershipChanged', 'op', served)::text)
        FROM unnest(v_stored.ops) AS served;
        RETURN 'removed';
    END IF;
    RETURN 'absent';
END
$$;

CREATE OR REPLACE FUNCTION {schema}.members_of(p_op text, p_asker text)
RETURNS TABLE (
    r_group text, r_live bigint, r_credits bigint, r_running bigint, r_local bigint, r_local_credits bigint
)
LANGUAGE sql STABLE AS $$
    SELECT r.grp, count(*), sum(r.advertised_credits)::bigint,
           {schema}.group_running_attempts(p_op, r.grp, clock.now),
           count(*) FILTER (WHERE r.node_id = p_asker),
           coalesce(sum(r.advertised_credits) FILTER (WHERE r.node_id = p_asker), 0)::bigint
    FROM (SELECT {schema}.backend_now() AS now) AS clock
    CROSS JOIN {schema}.registration_ops ro
    JOIN {schema}.registrations r ON r.reg_id = ro.reg_id
    WHERE ro.op = p_op AND r.expires_at > clock.now
    GROUP BY r.grp, clock.now
    ORDER BY r.grp
$$;

CREATE OR REPLACE FUNCTION {schema}.registrations_page(p_after text, p_limit bigint, p_op text, p_group text, p_node text)
RETURNS TABLE (
    r_reg_id text, r_client_id text, r_session_id text, r_node_id text, r_group text, r_ops text[],
    r_capacity bigint, r_credits bigint, r_label_names text[], r_label_values text[], r_lease_ttl bigint,
    r_expires_at bigint, r_sdk text
)
LANGUAGE sql STABLE AS $$
    SELECT r.reg_id, r.client_id, r.session_id, r.node_id, r.grp, r.ops, r.capacity, r.advertised_credits,
           r.label_names, r.label_values, r.lease_ttl, r.expires_at, r.sdk
    FROM {schema}.registrations r
    WHERE r.expires_at > {schema}.backend_now()
      AND (p_after IS NULL OR r.reg_id > p_after)
      AND (p_group IS NULL OR r.grp = p_group)
      AND (p_node IS NULL OR r.node_id = p_node)
      AND (p_op IS NULL OR p_op = ANY (r.ops))
    ORDER BY r.reg_id
    LIMIT p_limit
$$;

CREATE OR REPLACE FUNCTION {schema}.sweep_registrations(p_batch bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_gone {schema}.registrations%ROWTYPE;
    v_count bigint := 0;
BEGIN
    FOR v_gone IN
        SELECT * FROM {schema}.registrations WHERE expires_at <= v_now
        ORDER BY expires_at LIMIT p_batch FOR UPDATE SKIP LOCKED
    LOOP
        DELETE FROM {schema}.registrations WHERE reg_id = v_gone.reg_id;
        DELETE FROM {schema}.registration_ops WHERE reg_id = v_gone.reg_id;
        PERFORM {schema}.publish_event('membership', jsonb_build_object('event', 'MembershipChanged', 'op', served)::text)
        FROM unnest(v_gone.ops) AS served;
        v_count := v_count + 1;
    END LOOP;
    RETURN v_count;
END
$$;
