CREATE TABLE IF NOT EXISTS {schema}.sampler (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    node_id text NOT NULL,
    expires_at bigint NOT NULL
);

CREATE OR REPLACE FUNCTION {schema}.acquire_sampler(p_node_id text, p_ttl bigint)
RETURNS TABLE (r_outcome text, r_holder text, r_now bigint)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_end bigint := {schema}.lease_end(v_now, p_ttl);
    v_granted boolean;
    v_holder text;
BEGIN
    IF v_end IS NULL THEN
        RETURN QUERY SELECT 'beyond_time_range'::text, NULL::text, v_now;
        RETURN;
    END IF;
    INSERT INTO {schema}.sampler AS s (singleton, node_id, expires_at) VALUES (true, p_node_id, v_end)
    ON CONFLICT (singleton) DO UPDATE SET node_id = EXCLUDED.node_id, expires_at = EXCLUDED.expires_at
    WHERE s.node_id = EXCLUDED.node_id OR s.expires_at <= v_now
    RETURNING true INTO v_granted;
    IF v_granted THEN
        RETURN QUERY SELECT 'held'::text, NULL::text, v_now;
        RETURN;
    END IF;
    SELECT s.node_id INTO v_holder FROM {schema}.sampler s;
    RETURN QUERY SELECT 'held_by'::text, v_holder, v_now;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.release_sampler(p_node_id text) RETURNS void
LANGUAGE sql AS $$
    DELETE FROM {schema}.sampler WHERE node_id = p_node_id
$$;
