CREATE OR REPLACE FUNCTION {schema}.backend_instant() RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT current_setting('ostrel.test_now')::bigint
$$;
CREATE OR REPLACE FUNCTION {schema}.backend_now() RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT current_setting('ostrel.test_now')::bigint
$$;
