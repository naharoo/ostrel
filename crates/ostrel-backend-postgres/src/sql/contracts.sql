CREATE TABLE IF NOT EXISTS {schema}.contract_seq (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    seq bigint NOT NULL
);
INSERT INTO {schema}.contract_seq (singleton, seq) VALUES (true, 0) ON CONFLICT (singleton) DO NOTHING;

CREATE TABLE IF NOT EXISTS {schema}.contracts (
    package text PRIMARY KEY,
    latest bigint NOT NULL,
    deleted boolean NOT NULL,
    last_seq bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS contracts_by_change ON {schema}.contracts (last_seq);

CREATE TABLE IF NOT EXISTS {schema}.revisions (
    package text NOT NULL,
    revision bigint NOT NULL,
    content_hash text NOT NULL,
    descriptor_set bytea NOT NULL,
    pushed_by text NOT NULL,
    pushed_at bigint NOT NULL,
    forced boolean NOT NULL,
    change_summary text NOT NULL,
    PRIMARY KEY (package, revision)
);

CREATE OR REPLACE FUNCTION {schema}.record_contract_change(p_package text, p_seq bigint, p_latest bigint, p_deleted boolean)
RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO {schema}.contracts (package, latest, deleted, last_seq)
    VALUES (p_package, p_latest, p_deleted, p_seq + 1)
    ON CONFLICT (package) DO UPDATE SET latest = EXCLUDED.latest, deleted = EXCLUDED.deleted, last_seq = EXCLUDED.last_seq;
    UPDATE {schema}.contract_seq SET seq = p_seq + 1;
    PERFORM {schema}.publish_event('contracts', jsonb_build_object('event', 'ContractsChanged', 'seq', p_seq + 1)::text);
END
$$;

CREATE OR REPLACE FUNCTION {schema}.put_revision(
    p_package text, p_content_hash text, p_descriptor_set bytea, p_pushed_by text,
    p_forced boolean, p_change_summary text, p_expect_seq bigint
) RETURNS TABLE (r_outcome text, r_seq bigint, r_revision bigint)
LANGUAGE plpgsql AS $$
DECLARE
    v_seq bigint;
    v_latest bigint;
    v_deleted boolean;
    v_hash text;
    v_revision bigint;
BEGIN
    SELECT cs.seq INTO v_seq FROM {schema}.contract_seq cs FOR UPDATE;
    SELECT c.latest, c.deleted INTO v_latest, v_deleted FROM {schema}.contracts c WHERE c.package = p_package;
    IF FOUND AND NOT v_deleted THEN
        SELECT r.content_hash INTO v_hash FROM {schema}.revisions r WHERE r.package = p_package AND r.revision = v_latest;
        IF v_hash = p_content_hash THEN
            RETURN QUERY SELECT 'unchanged'::text, NULL::bigint, v_latest;
            RETURN;
        END IF;
    END IF;
    IF v_seq <> p_expect_seq THEN
        RETURN QUERY SELECT 'seq_mismatch'::text, v_seq, NULL::bigint;
        RETURN;
    END IF;
    IF v_seq = 9223372036854775807 THEN
        RETURN QUERY SELECT 'seq_exhausted'::text, NULL::bigint, NULL::bigint;
        RETURN;
    END IF;
    v_revision := coalesce(v_latest, 0) + 1;
    IF v_revision > 4294967295 THEN
        RETURN QUERY SELECT 'revisions_exhausted'::text, NULL::bigint, NULL::bigint;
        RETURN;
    END IF;
    INSERT INTO {schema}.revisions (package, revision, content_hash, descriptor_set, pushed_by, pushed_at, forced, change_summary)
    VALUES (p_package, v_revision, p_content_hash, p_descriptor_set, p_pushed_by, {schema}.backend_now(), p_forced, p_change_summary);
    PERFORM {schema}.record_contract_change(p_package, v_seq, v_revision, false);
    RETURN QUERY SELECT 'written'::text, v_seq + 1, v_revision;
END
$$;

CREATE OR REPLACE FUNCTION {schema}.delete_contract(p_package text, p_expect_seq bigint, p_ops text[])
RETURNS TABLE (r_outcome text, r_seq bigint, r_revision bigint, r_ops text[])
LANGUAGE plpgsql AS $$
DECLARE
    v_seq bigint;
    v_latest bigint;
    v_deleted boolean;
    v_in_use text[];
    v_lapsed record;
BEGIN
    SELECT cs.seq INTO v_seq FROM {schema}.contract_seq cs FOR UPDATE;
    SELECT c.latest, c.deleted INTO v_latest, v_deleted FROM {schema}.contracts c WHERE c.package = p_package;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'unknown'::text, NULL::bigint, NULL::bigint, NULL::text[];
        RETURN;
    END IF;
    IF v_deleted THEN
        RETURN QUERY SELECT 'unchanged'::text, NULL::bigint, v_latest, NULL::text[];
        RETURN;
    END IF;
    IF v_seq <> p_expect_seq THEN
        RETURN QUERY SELECT 'seq_mismatch'::text, v_seq, NULL::bigint, NULL::text[];
        RETURN;
    END IF;
    PERFORM {schema}.lock_ops(p_ops, true);
    -- A renewal does not take the op locks and decides by a time it read before it waited for its row, so the
    -- rows are locked before they are judged: a renewal that came first has landed, and one that comes later
    -- finds the lapsed registrations deleted below.
    PERFORM 1 FROM {schema}.registrations r
    WHERE r.reg_id IN (SELECT ro.reg_id FROM {schema}.registration_ops ro WHERE ro.op = ANY (p_ops))
    ORDER BY r.reg_id FOR UPDATE;
    SELECT coalesce(array_agg(served ORDER BY served), ARRAY[]::text[]) INTO v_in_use
    FROM unnest(p_ops) AS served
    WHERE EXISTS (
        SELECT FROM {schema}.registration_ops ro
        JOIN {schema}.registrations r ON r.reg_id = ro.reg_id
        WHERE ro.op = served AND r.expires_at > {schema}.backend_now()
    ) OR EXISTS (
        SELECT FROM {schema}.calls c
        WHERE c.op = served AND c.state <> 'COMPLETED'
          AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
    );
    IF cardinality(v_in_use) > 0 THEN
        RETURN QUERY SELECT 'in_use'::text, NULL::bigint, NULL::bigint, v_in_use;
        RETURN;
    END IF;
    IF v_seq = 9223372036854775807 THEN
        RETURN QUERY SELECT 'seq_exhausted'::text, NULL::bigint, NULL::bigint, NULL::text[];
        RETURN;
    END IF;
    FOR v_lapsed IN
        SELECT r.reg_id, r.ops FROM {schema}.registrations r
        WHERE r.reg_id IN (SELECT ro.reg_id FROM {schema}.registration_ops ro WHERE ro.op = ANY (p_ops))
        ORDER BY r.reg_id
    LOOP
        DELETE FROM {schema}.registrations WHERE reg_id = v_lapsed.reg_id;
        DELETE FROM {schema}.registration_ops WHERE reg_id = v_lapsed.reg_id;
        PERFORM {schema}.publish_event('membership', jsonb_build_object('event', 'MembershipChanged', 'op', served)::text)
        FROM unnest(v_lapsed.ops) AS served;
    END LOOP;
    DELETE FROM {schema}.revisions WHERE package = p_package;
    PERFORM {schema}.record_contract_change(p_package, v_seq, v_latest, true);
    RETURN QUERY SELECT 'written'::text, v_seq + 1, v_latest, NULL::text[];
END
$$;

CREATE OR REPLACE FUNCTION {schema}.contracts_since(p_since bigint)
RETURNS TABLE (
    r_current bigint, r_package text, r_deleted boolean, r_revision bigint, r_content_hash text,
    r_pushed_by text, r_pushed_at bigint, r_forced boolean, r_change_summary text, r_descriptor_set bytea
)
LANGUAGE sql STABLE AS $$
    WITH bound AS (
        SELECT cs.seq AS cur_seq, CASE WHEN p_since > cs.seq THEN 0 ELSE p_since END AS since_seq
        FROM {schema}.contract_seq cs
    )
    SELECT bound.cur_seq, c.package, c.deleted, r.revision, r.content_hash, r.pushed_by, r.pushed_at, r.forced,
           r.change_summary, r.descriptor_set
    FROM bound
    LEFT JOIN {schema}.contracts c ON c.last_seq > bound.since_seq
    LEFT JOIN {schema}.revisions r ON r.package = c.package AND r.revision = c.latest AND NOT c.deleted
    ORDER BY c.last_seq
$$;

CREATE OR REPLACE FUNCTION {schema}.revision_of(p_package text, p_revision bigint)
RETURNS TABLE (
    r_revision bigint, r_content_hash text, r_pushed_by text, r_pushed_at bigint, r_forced boolean,
    r_change_summary text, r_descriptor_set bytea
)
LANGUAGE sql STABLE AS $$
    SELECT r.revision, r.content_hash, r.pushed_by, r.pushed_at, r.forced, r.change_summary, r.descriptor_set
    FROM {schema}.revisions r WHERE r.package = p_package AND r.revision = p_revision
$$;

CREATE OR REPLACE FUNCTION {schema}.revisions_of(p_package text)
RETURNS TABLE (
    r_revision bigint, r_content_hash text, r_pushed_by text, r_pushed_at bigint, r_forced boolean,
    r_change_summary text
)
LANGUAGE sql STABLE AS $$
    SELECT r.revision, r.content_hash, r.pushed_by, r.pushed_at, r.forced, r.change_summary
    FROM {schema}.revisions r WHERE r.package = p_package ORDER BY r.revision
$$;

CREATE OR REPLACE FUNCTION {schema}.sweep_revisions(p_batch bigint, p_retained bigint, p_age bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_cutoff bigint := {schema}.backend_now() - p_age;
    v_deleted bigint;
BEGIN
    WITH ranked AS (
        SELECT r.package, r.revision,
               row_number() OVER (PARTITION BY r.package ORDER BY r.revision DESC) AS from_latest,
               lead(r.pushed_at) OVER (PARTITION BY r.package ORDER BY r.revision) AS replaced_at
        FROM {schema}.revisions r
    ), due AS (
        SELECT package, revision FROM ranked
        WHERE from_latest > p_retained AND replaced_at <= v_cutoff
        ORDER BY replaced_at, package, revision
        LIMIT p_batch
    ), gone AS (
        DELETE FROM {schema}.revisions r USING due WHERE r.package = due.package AND r.revision = due.revision
        RETURNING 1
    )
    SELECT count(*) INTO v_deleted FROM gone;
    RETURN v_deleted;
END
$$;
