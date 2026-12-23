CREATE OR REPLACE FUNCTION {schema}.cluster_counts()
RETURNS TABLE (r_kind text, r_op text, r_group text, r_count bigint, r_credits bigint)
LANGUAGE sql STABLE AS $$
    SELECT 'registrations'::text, ro.op, r.grp, count(*), sum(greatest(r.advertised_credits - r.claimed, 0))::bigint
    FROM (SELECT {schema}.backend_now() AS now) AS clock
    CROSS JOIN {schema}.registration_ops ro
    JOIN {schema}.registrations r ON r.reg_id = ro.reg_id
    WHERE r.expires_at > clock.now
    GROUP BY ro.op, r.grp
$$;
