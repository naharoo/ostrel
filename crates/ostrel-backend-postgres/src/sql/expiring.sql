-- The claims of expired entries and the sweeps. None of them waits for a row another transaction holds: a claim, an
-- acknowledgement and a release take the entries they act on `FOR UPDATE SKIP LOCKED`, because a transition that
-- holds an entry moves or deletes it, and an entry so changed is not the claim's any more; a sweep takes the rows it
-- deletes the same way and passes a row it cannot take. What a claim does wait for is the advisory lock of its own id,
-- taken before any row, so that a claim sent twice at once is one claim.

-- Up to p_batch entries of the kind that are due, earliest first, each hidden until p_ttl has passed by the claim
-- p_claim_id. The answer is a head row, tagged `claimed` (or `claim_reused`, or `beyond_time_range`), and then a row
-- tagged `entry` for each entry. A claim whose hold lasts is remembered, so a repeat of it returns the entries it
-- still holds and changes nothing; a claim whose hold has lapsed is not remembered, and its id claims afresh.
CREATE OR REPLACE FUNCTION {schema}.claim_expired(p_claim_id text, p_kind text, p_batch bigint, p_ttl bigint)
RETURNS TABLE (r_tag text, r_id text, r_number bigint)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_hidden bigint := {schema}.lease_end(v_now, p_ttl);
    v_record {schema}.expiry_claims%ROWTYPE;
BEGIN
    IF v_hidden IS NULL THEN
        RETURN QUERY SELECT 'beyond_time_range'::text, NULL::text, v_now;
        RETURN;
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended('{schema}.expiry_claim:' || p_kind || ':' || p_claim_id, 0));
    DELETE FROM {schema}.expiry_claims
    WHERE kind = p_kind AND claim_id = p_claim_id AND hidden_until <= v_now;
    DELETE FROM {schema}.expiry_claims c
    WHERE (c.kind, c.claim_id) IN (
        SELECT l.kind, l.claim_id FROM {schema}.expiry_claims l
        WHERE l.kind = p_kind AND l.hidden_until <= v_now
        ORDER BY l.hidden_until LIMIT 100 FOR UPDATE SKIP LOCKED
    );
    SELECT * INTO v_record FROM {schema}.expiry_claims WHERE kind = p_kind AND claim_id = p_claim_id;
    IF FOUND THEN
        IF v_record.batch <> p_batch OR v_record.claim_ttl <> p_ttl THEN
            RETURN QUERY SELECT 'claim_reused'::text, NULL::text, NULL::bigint;
            RETURN;
        END IF;
        RETURN QUERY SELECT 'claimed'::text, NULL::text, NULL::bigint;
        RETURN QUERY SELECT 'entry'::text, e.subject, NULL::bigint
        FROM {schema}.expiry e
        WHERE e.kind = p_kind AND e.claim_id = p_claim_id
          AND e.held_until = v_record.hidden_until
        ORDER BY e.subject COLLATE "C";
        RETURN;
    END IF;
    INSERT INTO {schema}.expiry_claims (kind, claim_id, batch, claim_ttl, hidden_until)
    VALUES (p_kind, p_claim_id, p_batch, p_ttl, v_hidden);
    RETURN QUERY SELECT 'claimed'::text, NULL::text, NULL::bigint;
    RETURN QUERY
    WITH due AS (
        SELECT e.kind, e.subject, e.due_at FROM {schema}.expiry e
        WHERE e.kind = p_kind AND e.due_at <= v_now
        ORDER BY e.due_at, e.subject COLLATE "C" LIMIT p_batch FOR UPDATE SKIP LOCKED
    ), taken AS (
        UPDATE {schema}.expiry e SET due_at = v_hidden, claim_id = p_claim_id, held_until = v_hidden
        FROM due WHERE e.kind = due.kind AND e.subject = due.subject
        RETURNING e.subject, due.due_at AS was_due
    )
    SELECT 'entry'::text, t.subject, NULL::bigint FROM taken t ORDER BY t.was_due, t.subject COLLATE "C";
END
$$;

-- Gives up the live claim: the entries it still holds are due now. A claim that is unknown, lapsed or released
-- changes nothing but its own record.
CREATE OR REPLACE FUNCTION {schema}.release_expired(p_kind text, p_claim_id text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_record {schema}.expiry_claims%ROWTYPE;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended('{schema}.expiry_claim:' || p_kind || ':' || p_claim_id, 0));
    SELECT * INTO v_record FROM {schema}.expiry_claims WHERE kind = p_kind AND claim_id = p_claim_id;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    IF v_record.hidden_until > v_now THEN
        UPDATE {schema}.expiry e SET due_at = v_now, claim_id = NULL, held_until = NULL
        WHERE (e.kind, e.subject) IN (
            SELECT h.kind, h.subject FROM {schema}.expiry h
            WHERE h.kind = p_kind AND h.claim_id = p_claim_id
              AND h.held_until = v_record.hidden_until
            FOR UPDATE SKIP LOCKED
        );
    END IF;
    DELETE FROM {schema}.expiry_claims WHERE kind = p_kind AND claim_id = p_claim_id;
END
$$;

-- Removes the entries of the kind with these ids that the claim holds. Every transition that moves an entry clears
-- its holder, so an entry that was moved, deleted or taken by another claim is not the claim's. One that a transition
-- holds at this moment is passed: that transition moves or deletes it, and one that stays is handled again once its
-- hold ends.
CREATE OR REPLACE FUNCTION {schema}.ack_expired(p_kind text, p_claim_id text, p_ids text[]) RETURNS void
LANGUAGE sql AS $$
    DELETE FROM {schema}.expiry e
    WHERE (e.kind, e.subject) IN (
        SELECT h.kind, h.subject FROM {schema}.expiry h
        WHERE h.kind = p_kind AND h.subject = ANY (p_ids) AND h.claim_id = p_claim_id
        FOR UPDATE SKIP LOCKED
    )
$$;

-- Deletes up to p_batch calls that have expired with everything that hangs on them, and then up to p_batch of the
-- claims that can no longer be sent again. A call a transaction holds is passed. The claims come last, and are
-- taken without waiting, so that nothing this function waits for is held by a claim that waits for a claim row.
-- Answers how many calls it deleted.
CREATE OR REPLACE FUNCTION {schema}.sweep_calls(p_batch bigint, p_replay_window bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_call text;
    v_swept bigint := 0;
BEGIN
    FOR v_call IN
        SELECT c.call_id FROM {schema}.calls c
        WHERE c.expires_at IS NOT NULL AND c.expires_at <= v_now
        ORDER BY c.expires_at LIMIT p_batch FOR UPDATE SKIP LOCKED
    LOOP
        PERFORM {schema}.purge_call(v_call);
        v_swept := v_swept + 1;
    END LOOP;
    DELETE FROM {schema}.claims
    WHERE claim_id IN (
        SELECT k.claim_id FROM {schema}.claims k
        WHERE k.claimed_at <= v_now - p_replay_window
        ORDER BY k.claimed_at LIMIT p_batch FOR UPDATE SKIP LOCKED
    );
    RETURN v_swept;
END
$$;

-- Drops the result of up to p_batch calls that have expired and whose result is not dropped yet; the calls stay
-- until the sweep of calls. Answers how many calls it dropped the result of.
CREATE OR REPLACE FUNCTION {schema}.sweep_results(p_batch bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_dropped bigint;
BEGIN
    WITH due AS (
        SELECT c.call_id FROM {schema}.calls c
        WHERE c.expires_at IS NOT NULL AND c.expires_at <= v_now AND NOT c.result_dropped
        ORDER BY c.expires_at LIMIT p_batch FOR UPDATE SKIP LOCKED
    ), dropped AS (
        UPDATE {schema}.calls c SET result = NULL, result_size = NULL, result_dropped = true
        FROM due WHERE c.call_id = due.call_id RETURNING c.call_id
    ), branches AS (
        UPDATE {schema}.call_branches b SET payload = NULL, decided_payload = NULL
        FROM dropped WHERE b.call_id = dropped.call_id RETURNING 1
    )
    SELECT count(*) INTO v_dropped FROM dropped;
    RETURN v_dropped;
END
$$;

-- Deletes up to p_batch of: the records that have expired p_margin ago, then the answers that have expired p_margin
-- ago, then the records of calls in flight whose call is gone. The margin keeps a record and an answer for a resend
-- whose transaction read the clock earlier than this one and waited for a lock for the length of a command. The
-- records in flight are looked at oldest first, as many as the batch left; one whose call lives goes to the back,
-- so that a run of them never hides a gone one behind it. Answers how many it deleted.
CREATE OR REPLACE FUNCTION {schema}.sweep_dedup(p_batch bigint, p_margin bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_records bigint;
    v_answers bigint;
    v_room bigint;
    v_gone bigint := 0;
    v_record {schema}.dedup_records%ROWTYPE;
BEGIN
    WITH due AS (
        SELECT d.name FROM {schema}.dedup_records d
        WHERE d.expires_at IS NOT NULL AND d.expires_at <= v_now - p_margin
        ORDER BY d.expires_at LIMIT p_batch FOR UPDATE SKIP LOCKED
    ), deleted AS (
        DELETE FROM {schema}.dedup_records d USING due WHERE d.name = due.name RETURNING 1
    )
    SELECT count(*) INTO v_records FROM deleted;
    WITH due AS (
        SELECT a.call_id FROM {schema}.admit_answers a
        WHERE a.expires_at <= v_now - p_margin
        ORDER BY a.expires_at LIMIT p_batch - v_records FOR UPDATE SKIP LOCKED
    ), deleted AS (
        DELETE FROM {schema}.admit_answers a USING due WHERE a.call_id = due.call_id RETURNING 1
    )
    SELECT count(*) INTO v_answers FROM deleted;
    v_room := p_batch - v_records - v_answers;
    IF v_room > 0 THEN
        FOR v_record IN
            SELECT d.* FROM {schema}.dedup_records d
            WHERE d.state = 'IN_FLIGHT'
            ORDER BY d.looked_at LIMIT v_room FOR UPDATE SKIP LOCKED
        LOOP
            IF EXISTS (SELECT FROM {schema}.calls c WHERE c.call_id = v_record.call_id) THEN
                UPDATE {schema}.dedup_records SET looked_at = nextval('{schema}.dedup_looks')
                WHERE name = v_record.name;
            ELSE
                DELETE FROM {schema}.dedup_records WHERE name = v_record.name;
                v_gone := v_gone + 1;
            END IF;
        END LOOP;
    END IF;
    RETURN v_records + v_answers + v_gone;
END
$$;

-- Deletes up to p_batch rate states that can no longer throttle, then prunes up to what the batch left of the
-- concurrency slots held by calls that no longer hold one. Answers how many it deleted and pruned.
CREATE OR REPLACE FUNCTION {schema}.sweep_quotas(p_batch bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_rates bigint;
    v_slots bigint := 0;
BEGIN
    WITH due AS (
        SELECT r.key FROM {schema}.quota_rates r
        WHERE r.tat <= v_now ORDER BY r.tat LIMIT p_batch FOR UPDATE SKIP LOCKED
    ), deleted AS (
        DELETE FROM {schema}.quota_rates r USING due WHERE r.key = due.key RETURNING 1
    )
    SELECT count(*) INTO v_rates FROM deleted;
    IF v_rates < p_batch THEN
        WITH stale AS (
            SELECT s.key, s.call_id FROM {schema}.quota_slots s
            WHERE NOT {schema}.holds_slot(s.call_id, v_now)
            ORDER BY s.taken_at LIMIT p_batch - v_rates FOR UPDATE SKIP LOCKED
        ), deleted AS (
            DELETE FROM {schema}.quota_slots s USING stale
            WHERE s.key = stale.key AND s.call_id = stale.call_id RETURNING 1
        )
        SELECT count(*) INTO v_slots FROM deleted;
    END IF;
    RETURN v_rates + v_slots;
END
$$;
