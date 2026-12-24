-- Test support, installed only for a Backend on an injected clock: loses the row of a call and nothing else, as a
-- failover that lost its write would.
CREATE OR REPLACE FUNCTION {schema}.lose_call(p_call_id text) RETURNS void
LANGUAGE sql AS $$
    DELETE FROM {schema}.calls WHERE call_id = p_call_id
$$;
