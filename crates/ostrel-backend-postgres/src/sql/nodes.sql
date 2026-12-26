CREATE TABLE IF NOT EXISTS {schema}.nodes (
    node_id text PRIMARY KEY,
    version text NOT NULL,
    started_at bigint NOT NULL,
    connections bigint,
    sessions bigint,
    draining boolean,
    lease_ends_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS nodes_by_lease_end ON {schema}.nodes (lease_ends_at);

CREATE OR REPLACE FUNCTION {schema}.node_heartbeat(
    p_node_id text, p_version text, p_started_at bigint, p_ttl bigint,
    p_connections bigint, p_sessions bigint, p_draining boolean
) RETURNS TABLE (r_outcome text, r_now bigint)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_end bigint := {schema}.lease_end(v_now, p_ttl);
BEGIN
    IF v_end IS NULL THEN
        RETURN QUERY SELECT 'beyond_time_range'::text, v_now;
        RETURN;
    END IF;
    INSERT INTO {schema}.nodes (node_id, version, started_at, connections, sessions, draining, lease_ends_at)
    VALUES (p_node_id, p_version, p_started_at, p_connections, p_sessions, p_draining, v_end)
    ON CONFLICT (node_id) DO UPDATE SET
        version = EXCLUDED.version, started_at = EXCLUDED.started_at, connections = EXCLUDED.connections,
        sessions = EXCLUDED.sessions, draining = EXCLUDED.draining, lease_ends_at = EXCLUDED.lease_ends_at;
    INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('NodeLease', p_node_id, v_end)
    ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    RETURN QUERY SELECT 'ok'::text, v_now;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.node_leave(p_node_id text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
BEGIN
    DELETE FROM {schema}.nodes WHERE node_id = p_node_id;
    UPDATE {schema}.expiry SET due_at = v_now, claim_id = NULL, held_until = NULL
    WHERE kind = 'NodeLease' AND subject = p_node_id AND (due_at > v_now OR held_until > v_now);
END
$$;

CREATE OR REPLACE FUNCTION {schema}.live_nodes()
RETURNS TABLE (
    r_node_id text, r_version text, r_started_at bigint, r_lease_ends_at bigint,
    r_connections bigint, r_sessions bigint, r_draining boolean
)
LANGUAGE sql STABLE AS $$
    SELECT n.node_id, n.version, n.started_at, n.lease_ends_at, n.connections, n.sessions, n.draining
    FROM {schema}.nodes n
    WHERE n.lease_ends_at > {schema}.backend_now()
    ORDER BY n.node_id
$$;

CREATE OR REPLACE FUNCTION {schema}.sweep_nodes(p_batch bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_deleted bigint;
BEGIN
    WITH due AS (
        SELECT node_id FROM {schema}.nodes WHERE lease_ends_at <= v_now
        ORDER BY lease_ends_at LIMIT p_batch FOR UPDATE SKIP LOCKED
    ), gone AS (
        DELETE FROM {schema}.nodes n USING due WHERE n.node_id = due.node_id RETURNING 1
    )
    SELECT count(*) INTO v_deleted FROM gone;
    RETURN v_deleted;
END
$$;
