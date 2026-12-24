-- The stored result of a call: its outcome and its response, and for a Broadcast the decided result of each of its
-- branches in the order the dispatch named their groups, the row of the call first. A call that has not completed,
-- one whose result was dropped and one that expired have none.
CREATE OR REPLACE FUNCTION {schema}.call_result(p_call_id text)
RETURNS TABLE (
    r_kind text, r_branch text, r_position integer,
    r_out_code text, r_out_executed text, r_out_attempts integer, r_out_details bytea, r_payload bytea
)
LANGUAGE sql STABLE AS $$
    SELECT 'call'::text, NULL::text, 0, (c.outcome).code, (c.outcome).executed, (c.outcome).attempts,
           (c.outcome).details, c.result
    FROM {schema}.calls c
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
      AND (c.outcome).code IS NOT NULL AND c.result IS NOT NULL
    UNION ALL
    SELECT 'branch'::text, b.branch, b.position, (b.decided).code, (b.decided).executed, (b.decided).attempts,
           (b.decided).details, b.decided_payload
    FROM {schema}.calls c JOIN {schema}.call_branches b ON b.call_id = c.call_id
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
      AND (c.outcome).code IS NOT NULL AND c.result IS NOT NULL AND b.branch <> ''
    ORDER BY 1 DESC, 3, 2
$$;

-- The results of the branches of a call as they stand, but for the branches in p_excluded: from the decision on,
-- the snapshot it fixed; before it, the branches that have ended, each with its own outcome and the response of its
-- winning result. The row of kind 'call' comes first and says that the call is there to be read, and a call that
-- is not a dispatched Broadcast has nothing else.
CREATE OR REPLACE FUNCTION {schema}.call_branch_results(p_call_id text, p_excluded text[])
RETURNS TABLE (
    r_kind text, r_branch text, r_position integer,
    r_out_code text, r_out_executed text, r_out_attempts integer, r_out_details bytea, r_payload bytea
)
LANGUAGE sql STABLE AS $$
    SELECT 'call'::text, NULL::text, 0, NULL::text, NULL::text, NULL::integer, NULL::bytea, NULL::bytea
    FROM {schema}.calls c
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
    UNION ALL
    SELECT 'branch'::text, b.branch, b.position, (b.decided).code, (b.decided).executed, (b.decided).attempts,
           (b.decided).details, b.decided_payload
    FROM {schema}.calls c JOIN {schema}.call_branches b ON b.call_id = c.call_id
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
      AND (c.decided).code IS NOT NULL AND b.branch <> '' AND NOT (b.branch = ANY (p_excluded))
    UNION ALL
    SELECT 'branch'::text, b.branch, b.position, (b.outcome).code, (b.outcome).executed, (b.outcome).attempts,
           (b.outcome).details, b.payload
    FROM {schema}.calls c JOIN {schema}.call_branches b ON b.call_id = c.call_id
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
      AND (c.decided).code IS NULL AND b.branch <> '' AND b.state = 'COMPLETED' AND NOT (b.branch = ANY (p_excluded))
    ORDER BY 1 DESC, 3, 2
$$;
