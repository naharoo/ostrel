-- The audit events in the order they were appended, each with the Backend millisecond it was appended in and the
-- time and action it carries, which a listing filters on; the event itself is an opaque blob.
CREATE TABLE IF NOT EXISTS {schema}.audit (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    appended_ms bigint NOT NULL,
    at_us bigint NOT NULL,
    action text NOT NULL,
    payload bytea NOT NULL
);
CREATE INDEX IF NOT EXISTS audit_by_appended ON {schema}.audit (appended_ms, seq);

-- Deletes the oldest events whose retention ended, as many as p_batch, up to the first that is kept; answers how
-- many. The events it deletes are taken in the order of their seq, passing one another transaction holds, so that
-- two writers that meet on the same front never wait for each other.
CREATE OR REPLACE FUNCTION {schema}.expire_audit(p_batch bigint, p_retention bigint, p_now bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_deleted bigint;
BEGIN
    WITH front AS (
        SELECT a.seq, a.at_us FROM {schema}.audit a ORDER BY a.seq LIMIT p_batch
    ), kept AS (
        SELECT min(seq) AS seq FROM front WHERE at_us > p_now - p_retention
    ), due AS (
        SELECT a.seq FROM {schema}.audit a
        JOIN front f ON f.seq = a.seq CROSS JOIN kept k
        WHERE k.seq IS NULL OR f.seq < k.seq
        ORDER BY a.seq FOR UPDATE OF a SKIP LOCKED
    ), deleted AS (
        DELETE FROM {schema}.audit a USING due d WHERE a.seq = d.seq RETURNING 1
    )
    SELECT count(*) INTO v_deleted FROM deleted;
    RETURN v_deleted;
END
$$;

-- Keeps the event after the ones kept before it, once as many as p_scan of the events whose retention ended are
-- deleted: an append does a bounded sliver of the expiry and the batched sweep remains the backstop, so a large
-- expired backlog never holds an append past its command timeout.
CREATE OR REPLACE FUNCTION {schema}.append_audit(
    p_at bigint, p_action text, p_payload bytea, p_retention bigint, p_bound bigint, p_scan bigint
) RETURNS text
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
BEGIN
    IF p_at > v_now + p_bound THEN
        RETURN 'beyond_bound';
    END IF;
    PERFORM {schema}.expire_audit(p_scan, p_retention, v_now);
    -- Never before the last event's millisecond, so appended_ms follows seq even when the clock steps back and
    -- the listing's floor, which assumes that order, skips nothing still inside its window.
    INSERT INTO {schema}.audit (appended_ms, at_us, action, payload)
    SELECT greatest(v_now / 1000, coalesce(max(a.appended_ms), 0)), p_at, p_action, p_payload
    FROM {schema}.audit a;
    RETURN 'ok';
END
$$;

CREATE OR REPLACE FUNCTION {schema}.sweep_audit(p_batch bigint, p_retention bigint) RETURNS bigint
LANGUAGE sql AS $$
    SELECT {schema}.expire_audit(p_batch, p_retention, {schema}.backend_now())
$$;

-- One page of a listing, newest appended first: the events after p_before (none: from the newest) that match, as
-- many as p_limit; the entries it looks at are the p_budget newest of those appended no earlier than the oldest
-- millisecond an event it could return was appended in, because an event is dated at most p_bound past the time
-- it was appended at. The row of kind 'next' holds the seq to go on from: that of the last event of the page when
-- one more matches, else that of the last entry looked at when the budget was spent.
CREATE OR REPLACE FUNCTION {schema}.audit_page(
    p_before bigint, p_action text, p_since bigint, p_retention bigint, p_limit bigint, p_budget bigint, p_bound bigint
) RETURNS TABLE (r_kind text, r_seq bigint, r_payload bytea)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_cutoff bigint := v_now - p_retention;
    v_oldest bigint;
    v_floor bigint;
BEGIN
    v_oldest := greatest(greatest(v_cutoff, coalesce(p_since, 0), 0) / 1000 - p_bound / 1000, 0);
    -- Two appends that overlapped can take their seqs in the opposite order of their milliseconds, so the first
    -- row by millisecond is not always the lowest seq in the window; the lowest of the first rows is.
    SELECT min(f.seq) INTO v_floor FROM (
        SELECT a.seq FROM {schema}.audit a WHERE a.appended_ms >= v_oldest ORDER BY a.appended_ms, a.seq LIMIT p_budget
    ) f;
    IF v_floor IS NULL THEN
        RETURN;
    END IF;
    RETURN QUERY
    WITH scan AS (
        SELECT w.seq, w.payload,
               w.at_us > v_cutoff AND (p_action IS NULL OR w.action = p_action)
                   AND (p_since IS NULL OR w.at_us >= p_since) AS hit
        FROM (
            SELECT a.seq, a.payload, a.at_us, a.action FROM {schema}.audit a
            WHERE a.seq >= v_floor AND (p_before IS NULL OR a.seq < p_before)
            ORDER BY a.seq DESC LIMIT p_budget
        ) w
    ), hits AS (
        SELECT s.seq, s.payload, row_number() OVER (ORDER BY s.seq DESC) AS n FROM scan s WHERE s.hit
    ), looked AS (
        SELECT count(*) AS entries, min(s.seq) AS oldest FROM scan s
    ), paged AS (
        SELECT 'event'::text AS kind, h.seq, h.payload FROM hits h WHERE h.n <= p_limit
        UNION ALL
        SELECT 'next'::text, c.seq, NULL::bytea
        FROM (
            SELECT coalesce(
                (SELECT h.seq FROM hits h WHERE h.n = p_limit AND EXISTS (SELECT FROM hits x WHERE x.n = p_limit + 1)),
                (SELECT l.oldest FROM looked l WHERE l.entries = p_budget)
            ) AS seq
        ) c
        WHERE c.seq IS NOT NULL
    )
    SELECT p.kind, p.seq, p.payload FROM paged p ORDER BY (p.kind = 'next'), p.seq DESC;
END
$$;
