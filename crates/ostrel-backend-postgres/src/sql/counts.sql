CREATE OR REPLACE FUNCTION {schema}.cluster_counts()
RETURNS TABLE (r_kind text, r_op text, r_group text, r_count bigint, r_credits bigint)
LANGUAGE sql STABLE AS $$
    SELECT 'calls'::text, c.op, NULL::text, count(*), NULL::bigint
    FROM {schema}.calls c
    WHERE c.state <> 'COMPLETED' AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
    GROUP BY c.op
    UNION ALL
    SELECT 'queues'::text, i.op, i.grp, count(*), NULL::bigint FROM {schema}.invocations i GROUP BY i.op, i.grp
    UNION ALL
    SELECT 'registrations'::text, ro.op, r.grp, count(*), sum(greatest(r.advertised_credits - r.claimed, 0))::bigint
    FROM (SELECT {schema}.backend_now() AS now) AS clock
    CROSS JOIN {schema}.registration_ops ro
    JOIN {schema}.registrations r ON r.reg_id = ro.reg_id
    WHERE r.expires_at > clock.now
    GROUP BY ro.op, r.grp
$$;
