CREATE OR REPLACE FUNCTION {schema}.backend_now() RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT (extract(epoch FROM now()) * 1000000)::bigint
$$;
