CREATE OR REPLACE FUNCTION {schema}.lease_end(p_now bigint, p_ttl bigint) RETURNS bigint
LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE WHEN p_ttl > {max_time_micros} - p_now THEN NULL ELSE p_now + p_ttl END
$$;

CREATE OR REPLACE FUNCTION {schema}.publish_event(p_channel text, p_payload text) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    NULL;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.publish_call_changed(p_call_id text, p_state text) RETURNS void
LANGUAGE sql AS $$
    SELECT {schema}.publish_event('call:' || p_call_id,
        jsonb_build_object('event', 'CallChanged', 'call_id', p_call_id, 'state', p_state)::text)
$$;

-- Every function takes its locks in the order the ADR "Locks are taken in one written order, and a claim never waits
-- for a call row" writes down: claim, contract sequence, ops, registrations, groups, call keys, call rows, queues.
CREATE OR REPLACE FUNCTION {schema}.lock_ops(p_ops text[], p_exclusive boolean) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_key bigint;
BEGIN
    FOR v_key IN
        SELECT DISTINCT hashtextextended('{schema}.op:' || served, 0) AS key FROM unnest(p_ops) AS served ORDER BY key
    LOOP
        IF p_exclusive THEN
            PERFORM pg_advisory_xact_lock(v_key);
        ELSE
            PERFORM pg_advisory_xact_lock_shared(v_key);
        END IF;
    END LOOP;
END
$$;
