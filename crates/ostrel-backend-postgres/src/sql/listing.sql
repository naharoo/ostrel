-- The live record of a dedup name: the window has not passed and an in-flight record has its call.
CREATE OR REPLACE FUNCTION {schema}.dedup_record_of(p_name text)
RETURNS TABLE (r_call_id text, r_request_hash text, r_state text, r_cached boolean, r_admitted_at bigint, r_expires_at bigint)
LANGUAGE sql STABLE AS $$
    SELECT d.call_id, d.request_hash, d.state, d.cached, d.admitted_at, d.expires_at
    FROM {schema}.dedup_records d
    WHERE d.name = p_name AND (d.expires_at IS NULL OR d.expires_at > {schema}.backend_now())
      AND (d.state <> 'IN_FLIGHT' OR EXISTS (SELECT FROM {schema}.calls c WHERE c.call_id = d.call_id))
$$;

-- One more call than the page holds, in the byte order of the call ids, from after a cursor.
CREATE OR REPLACE FUNCTION {schema}.list_calls(
    p_after text, p_wanted integer, p_op text, p_client text, p_tenant text, p_since bigint, p_states text[]
) RETURNS TABLE (
    r_call_id text, r_op text, r_state text, r_tenant text, r_scope text, r_client_id text, r_admitted_at bigint,
    r_deadline bigint, r_out_code text, r_out_executed text, r_out_attempts integer, r_out_details bytea
)
LANGUAGE sql STABLE AS $$
    SELECT c.call_id, c.op, c.state, c.tenant, c.scope, c.client_id, c.admitted_at, c.deadline,
           (c.outcome).code, (c.outcome).executed, (c.outcome).attempts, (c.outcome).details
    FROM {schema}.calls c
    WHERE (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
      AND c.call_id COLLATE "C" > coalesce(p_after, '') COLLATE "C"
      AND (p_op IS NULL OR c.op = p_op)
      AND (p_client IS NULL OR c.client_id = p_client)
      AND (p_tenant IS NULL OR c.tenant = p_tenant)
      AND (p_since IS NULL OR c.admitted_at >= p_since)
      AND (p_states IS NULL OR c.state = ANY (p_states))
    ORDER BY c.call_id COLLATE "C"
    LIMIT p_wanted
$$;
