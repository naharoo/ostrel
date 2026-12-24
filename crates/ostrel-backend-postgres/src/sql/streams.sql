-- One row for each stream channel of a streaming call, which exists once the channel was granted credit or took an
-- entry. It keeps the entry taken last whole, because that is the one entry that can be sent again after the reader
-- trimmed it.
CREATE TABLE IF NOT EXISTS {schema}.streams (
    call_id text NOT NULL,
    direction text NOT NULL,
    granted_seq bigint NOT NULL DEFAULT 0,
    granted_bytes bigint NOT NULL DEFAULT 0,
    last_seq bigint NOT NULL DEFAULT 0,
    cum_bytes bigint NOT NULL DEFAULT 0,
    closed boolean NOT NULL DEFAULT false,
    last_is_end boolean,
    last_payload bytea,
    last_charged bigint,
    PRIMARY KEY (call_id, direction)
);

-- The entries of a channel that its reader has not read past: an item has its payload, the end marker has none.
CREATE TABLE IF NOT EXISTS {schema}.stream_items (
    call_id text NOT NULL,
    direction text NOT NULL,
    seq bigint NOT NULL,
    payload bytea,
    charged bigint NOT NULL,
    PRIMARY KEY (call_id, direction, seq)
);

-- The streaming calls of a node are found by the caller's node and by the node of an attempt still running.
CREATE INDEX IF NOT EXISTS calls_streaming_by_caller ON {schema}.calls (caller_node)
    WHERE state <> 'COMPLETED'
      AND exchange_pattern IN ({exchange_channel}, {exchange_request_stream}, {exchange_stream_request});
CREATE INDEX IF NOT EXISTS attempts_running_by_node ON {schema}.attempts (node_id) WHERE ended_at IS NULL;

-- Why a call has no such channel, whatever its state: it is a Broadcast or has no stream at all, or its pattern has
-- the channel of the other direction alone.
CREATE OR REPLACE FUNCTION {schema}.stream_refusal(p_broadcast boolean, p_pattern integer, p_direction text)
RETURNS text
LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE
        WHEN p_broadcast
            OR p_pattern NOT IN ({exchange_channel}, {exchange_request_stream}, {exchange_stream_request})
            THEN 'not_streaming'
        WHEN (p_pattern = {exchange_request_stream} AND p_direction = 'up')
            OR (p_pattern = {exchange_stream_request} AND p_direction = 'down')
            THEN 'no_channel'
    END
$$;

CREATE OR REPLACE FUNCTION {schema}.publish_stream_activity(p_call_id text, p_direction text) RETURNS void
LANGUAGE sql AS $$
    SELECT {schema}.publish_event('call:' || p_call_id,
        jsonb_build_object('event', 'StreamActivity', 'call_id', p_call_id, 'direction', p_direction)::text)
$$;

-- Raises the credit of a channel to the cumulative values given: a grant never lowers either. A call that ended
-- takes none, and says so as a grant that did nothing.
CREATE OR REPLACE FUNCTION {schema}.stream_grant(
    p_call_id text, p_direction text, p_granted_seq bigint, p_granted_bytes bigint
) RETURNS text
LANGUAGE plpgsql AS $$
DECLARE
    v_call {schema}.calls%ROWTYPE;
    v_refusal text;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > {schema}.backend_now()) FOR UPDATE;
    IF NOT FOUND THEN
        RETURN 'unknown';
    END IF;
    v_refusal := {schema}.stream_refusal(v_call.broadcast, v_call.exchange_pattern, p_direction);
    IF v_refusal IS NOT NULL THEN
        RETURN v_refusal;
    END IF;
    IF v_call.state = 'COMPLETED' THEN
        RETURN 'ok';
    END IF;
    INSERT INTO {schema}.streams (call_id, direction, granted_seq, granted_bytes)
    VALUES (p_call_id, p_direction, p_granted_seq, p_granted_bytes)
    ON CONFLICT (call_id, direction) DO UPDATE
    SET granted_seq = greatest({schema}.streams.granted_seq, EXCLUDED.granted_seq),
        granted_bytes = greatest({schema}.streams.granted_bytes, EXCLUDED.granted_bytes);
    PERFORM {schema}.publish_stream_activity(p_call_id, p_direction);
    RETURN 'ok';
END
$$;

-- The state of a channel in one read: the grant and the counts of a channel nothing touched are zero.
CREATE OR REPLACE FUNCTION {schema}.stream_status(p_call_id text, p_direction text)
RETURNS TABLE (
    r_tag text, r_granted_seq bigint, r_granted_bytes bigint, r_last_seq bigint, r_cum_bytes bigint,
    r_closed boolean, r_ended boolean
)
LANGUAGE sql STABLE AS $$
    SELECT coalesce({schema}.stream_refusal(c.broadcast, c.exchange_pattern, p_direction), 'state'),
           coalesce(s.granted_seq, 0), coalesce(s.granted_bytes, 0), coalesce(s.last_seq, 0),
           coalesce(s.cum_bytes, 0), coalesce(s.closed, false), c.state = 'COMPLETED'
    FROM {schema}.calls c
    LEFT JOIN {schema}.streams s ON s.call_id = c.call_id AND s.direction = p_direction
    WHERE c.call_id = p_call_id AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
$$;

-- Takes an entry onto a channel, or says why not: the entry sent again is a duplicate, an ended call or a closed
-- channel takes none, the seq follows the last, and an item fits the credit. The idle clock of a claimed call
-- runs from every entry.
CREATE OR REPLACE FUNCTION {schema}.stream_append(
    p_call_id text, p_direction text, p_is_end boolean, p_seq bigint, p_payload bytea, p_charged bigint
) RETURNS TABLE (r_tag text, r_now bigint, r_idle bigint)
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_call {schema}.calls%ROWTYPE;
    v_channel {schema}.streams%ROWTYPE;
    v_refusal text;
    v_due bigint;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > v_now) FOR UPDATE;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'unknown'::text, v_now, NULL::bigint;
        RETURN;
    END IF;
    v_refusal := {schema}.stream_refusal(v_call.broadcast, v_call.exchange_pattern, p_direction);
    IF v_refusal IS NOT NULL THEN
        RETURN QUERY SELECT v_refusal, v_now, NULL::bigint;
        RETURN;
    END IF;
    IF v_call.state = 'COMPLETED' THEN
        RETURN QUERY SELECT 'closed'::text, v_now, NULL::bigint;
        RETURN;
    END IF;
    SELECT * INTO v_channel FROM {schema}.streams WHERE call_id = p_call_id AND direction = p_direction FOR UPDATE;
    IF NOT FOUND THEN
        v_channel.granted_seq := 0;
        v_channel.granted_bytes := 0;
        v_channel.last_seq := 0;
        v_channel.cum_bytes := 0;
        v_channel.closed := false;
    END IF;
    IF v_channel.last_seq = p_seq AND v_channel.last_is_end IS NOT NULL
        AND v_channel.last_is_end = p_is_end
        AND (p_is_end OR (v_channel.last_payload = p_payload AND v_channel.last_charged = p_charged)) THEN
        RETURN QUERY SELECT 'duplicate'::text, v_now, NULL::bigint;
        RETURN;
    END IF;
    IF v_channel.closed THEN
        RETURN QUERY SELECT 'closed'::text, v_now, NULL::bigint;
        RETURN;
    END IF;
    IF v_channel.last_seq + 1 <> p_seq THEN
        RETURN QUERY SELECT 'conflict'::text, v_now, NULL::bigint;
        RETURN;
    END IF;
    IF NOT p_is_end
        AND (p_seq > v_channel.granted_seq OR p_charged > v_channel.granted_bytes - v_channel.cum_bytes) THEN
        RETURN QUERY SELECT 'no_credit'::text, v_now, NULL::bigint;
        RETURN;
    END IF;
    IF v_call.stream_idle IS NOT NULL AND v_call.state = 'RUNNING' THEN
        v_due := {schema}.lease_end(v_now, v_call.stream_idle);
        IF v_due IS NULL THEN
            RETURN QUERY SELECT 'idle_beyond_range'::text, v_now, v_call.stream_idle;
            RETURN;
        END IF;
    END IF;
    INSERT INTO {schema}.stream_items (call_id, direction, seq, payload, charged)
    VALUES (p_call_id, p_direction, p_seq, p_payload, CASE WHEN p_is_end THEN 0 ELSE p_charged END);
    INSERT INTO {schema}.streams (call_id, direction, last_seq, cum_bytes, closed, last_is_end, last_payload,
                                  last_charged)
    VALUES (p_call_id, p_direction, p_seq, CASE WHEN p_is_end THEN 0 ELSE p_charged END, p_is_end, p_is_end,
            p_payload, CASE WHEN p_is_end THEN NULL ELSE p_charged END)
    ON CONFLICT (call_id, direction) DO UPDATE
    SET last_seq = EXCLUDED.last_seq,
        cum_bytes = {schema}.streams.cum_bytes + EXCLUDED.cum_bytes,
        closed = EXCLUDED.closed,
        last_is_end = EXCLUDED.last_is_end,
        last_payload = EXCLUDED.last_payload,
        last_charged = EXCLUDED.last_charged;
    IF v_due IS NOT NULL THEN
        INSERT INTO {schema}.expiry (kind, subject, due_at) VALUES ('StreamIdle', p_call_id, v_due)
        ON CONFLICT (kind, subject) DO UPDATE SET due_at = EXCLUDED.due_at, claim_id = NULL, held_until = NULL;
    END IF;
    PERFORM {schema}.publish_stream_activity(p_call_id, p_direction);
    RETURN QUERY SELECT 'ok'::text, v_now, NULL::bigint;
END
$$;

-- Trims what the reader has read past, in the order of the seq and passing an entry another transaction holds, which
-- the next read trims, and answers up to p_max entries from p_from_seq.
CREATE OR REPLACE FUNCTION {schema}.stream_read(p_call_id text, p_direction text, p_from_seq bigint, p_max bigint)
RETURNS TABLE (r_tag text, r_seq bigint, r_payload bytea, r_charged bigint)
LANGUAGE plpgsql AS $$
DECLARE
    v_call {schema}.calls%ROWTYPE;
    v_refusal text;
BEGIN
    SELECT * INTO v_call FROM {schema}.calls
    WHERE call_id = p_call_id AND (expires_at IS NULL OR expires_at > {schema}.backend_now());
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'unknown'::text, NULL::bigint, NULL::bytea, NULL::bigint;
        RETURN;
    END IF;
    v_refusal := {schema}.stream_refusal(v_call.broadcast, v_call.exchange_pattern, p_direction);
    IF v_refusal IS NOT NULL THEN
        RETURN QUERY SELECT v_refusal, NULL::bigint, NULL::bytea, NULL::bigint;
        RETURN;
    END IF;
    WITH trimmed AS (
        SELECT t.call_id, t.direction, t.seq FROM {schema}.stream_items t
        WHERE t.call_id = p_call_id AND t.direction = p_direction AND t.seq < p_from_seq
        ORDER BY t.seq FOR UPDATE SKIP LOCKED
    )
    DELETE FROM {schema}.stream_items i USING trimmed t
    WHERE i.call_id = t.call_id AND i.direction = t.direction AND i.seq = t.seq;
    RETURN QUERY
    SELECT 'item'::text, i.seq, i.payload, i.charged
    FROM {schema}.stream_items i
    WHERE i.call_id = p_call_id AND i.direction = p_direction AND i.seq >= p_from_seq
    ORDER BY i.seq LIMIT p_max;
END
$$;

-- Deletes the channels of up to p_batch calls whose end is p_retention past or that nobody can read any more,
-- passing a channel an append holds and waiting, in the order of the seq, for an entry a read is trimming, which a
-- read never waits to take; answers how many channels it deleted.
CREATE OR REPLACE FUNCTION {schema}.sweep_streams(p_batch bigint, p_retention bigint) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
    v_now bigint := {schema}.backend_now();
    v_swept bigint;
BEGIN
    WITH due AS (
        SELECT s.call_id FROM {schema}.streams s LEFT JOIN {schema}.calls c ON c.call_id = s.call_id
        WHERE c.call_id IS NULL
           OR (c.expires_at IS NOT NULL AND c.expires_at <= v_now)
           OR {schema}.lease_end(c.completed_at, p_retention) <= v_now
        GROUP BY s.call_id
        ORDER BY s.call_id COLLATE "C" LIMIT p_batch
    ), taken AS (
        SELECT s.call_id, s.direction FROM {schema}.streams s
        WHERE s.call_id IN (SELECT call_id FROM due) FOR UPDATE SKIP LOCKED
    ), held AS (
        SELECT i.call_id, i.direction, i.seq FROM {schema}.stream_items i
        JOIN taken t ON t.call_id = i.call_id AND t.direction = i.direction
        ORDER BY i.call_id COLLATE "C", i.direction COLLATE "C", i.seq FOR UPDATE OF i
    ), items AS (
        DELETE FROM {schema}.stream_items i USING held h
        WHERE i.call_id = h.call_id AND i.direction = h.direction AND i.seq = h.seq RETURNING 1
    ), channels AS (
        DELETE FROM {schema}.streams s USING taken t
        WHERE s.call_id = t.call_id AND s.direction = t.direction RETURNING 1
    )
    SELECT count(*) INTO v_swept FROM channels;
    RETURN v_swept;
END
$$;

-- The streaming calls that have not ended whose caller is on p_node or that have an attempt running on it.
CREATE OR REPLACE FUNCTION {schema}.streaming_calls_of(p_node text) RETURNS TABLE (r_call_id text)
LANGUAGE sql STABLE AS $$
    SELECT c.call_id FROM {schema}.calls c
    WHERE c.state <> 'COMPLETED' AND (c.expires_at IS NULL OR c.expires_at > {schema}.backend_now())
      AND c.exchange_pattern IN ({exchange_channel}, {exchange_request_stream}, {exchange_stream_request})
      AND (c.caller_node = p_node
           OR EXISTS (SELECT FROM {schema}.attempts a
                      WHERE a.call_id = c.call_id AND a.node_id = p_node AND a.ended_at IS NULL))
$$;
