-- The time at the call, for a stamp that orders rows by when they were written: a transaction that waited for a
-- lock before its write reads a later time than one that began after it and did not wait.
CREATE OR REPLACE FUNCTION {schema}.backend_instant() RETURNS bigint
LANGUAGE sql VOLATILE AS $$
    SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint
$$;
CREATE OR REPLACE FUNCTION {schema}.backend_now() RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT (extract(epoch FROM now()) * 1000000)::bigint
$$;
