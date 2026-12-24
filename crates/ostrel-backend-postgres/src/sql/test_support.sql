-- Test support, installed only for a Backend on an injected clock: loses the row of a call and nothing else, as a
-- failover that lost its write would.
CREATE OR REPLACE FUNCTION {schema}.lose_call(p_call_id text) RETURNS void
LANGUAGE sql AS $$
    DELETE FROM {schema}.calls WHERE call_id = p_call_id
$$;

-- Removes the facts the admission stores for the status of a call, as a call admitted by a node that stored none
-- lacks them, and nothing else; answers how many of them it removed.
CREATE OR REPLACE FUNCTION {schema}.forget_status_facts(p_call_id text, p_fields text[]) RETURNS bigint
LANGUAGE sql AS $$
    WITH forgotten AS (
        UPDATE {schema}.calls c
        SET timeout_ms = CASE WHEN 'timeout_ms' = ANY (p_fields) THEN NULL ELSE c.timeout_ms END,
            encrypt_payloads = CASE WHEN 'encrypt' = ANY (p_fields) THEN NULL ELSE c.encrypt_payloads END
        FROM (SELECT timeout_ms, encrypt_payloads FROM {schema}.calls WHERE call_id = p_call_id) before
        WHERE c.call_id = p_call_id
        RETURNING (CASE WHEN 'timeout_ms' = ANY (p_fields) AND before.timeout_ms IS NOT NULL THEN 1 ELSE 0 END)
                + (CASE WHEN 'encrypt' = ANY (p_fields) AND before.encrypt_payloads IS NOT NULL THEN 1 ELSE 0 END) AS removed
    )
    SELECT coalesce(sum(removed), 0)::bigint FROM forgotten
$$;
