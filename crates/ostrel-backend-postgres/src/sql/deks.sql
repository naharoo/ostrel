-- The wrapped data encryption keys, each kept as stored until its own expiry.
CREATE TABLE IF NOT EXISTS {schema}.deks (
    dek_id text PRIMARY KEY,
    payload bytea NOT NULL,
    expires_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS deks_by_expiry ON {schema}.deks (expires_at);

-- Keeps the key unless one of its id is kept already and has not expired, in which case the kept one stays: of two
-- puts at once the one that reaches the row second finds it committed and changes nothing.
CREATE OR REPLACE FUNCTION {schema}.put_dek(p_dek_id text, p_expires_at bigint, p_payload bytea) RETURNS text
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
BEGIN
    IF p_expires_at <= v_now THEN
        RETURN 'not_in_the_future';
    END IF;
    INSERT INTO {schema}.deks (dek_id, payload, expires_at) VALUES (p_dek_id, p_payload, p_expires_at)
    ON CONFLICT (dek_id) DO UPDATE SET payload = EXCLUDED.payload, expires_at = EXCLUDED.expires_at
    WHERE {schema}.deks.expires_at <= v_now;
    RETURN 'ok';
END
$$;

CREATE OR REPLACE FUNCTION {schema}.get_dek(p_dek_id text) RETURNS TABLE (r_payload bytea)
LANGUAGE sql STABLE AS $$
    SELECT payload FROM {schema}.deks WHERE dek_id = p_dek_id AND expires_at > {schema}.backend_now()
$$;

-- Deletes up to p_batch keys past their expiry, passing one a put holds; answers how many.
CREATE OR REPLACE FUNCTION {schema}.sweep_deks(p_batch bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_swept bigint;
BEGIN
    WITH due AS (
        SELECT dek_id FROM {schema}.deks WHERE expires_at <= v_now
        ORDER BY expires_at, dek_id COLLATE "C" LIMIT p_batch FOR UPDATE SKIP LOCKED
    ), deleted AS (
        DELETE FROM {schema}.deks d USING due WHERE d.dek_id = due.dek_id RETURNING 1
    )
    SELECT count(*) INTO v_swept FROM deleted;
    RETURN v_swept;
END
$$;
