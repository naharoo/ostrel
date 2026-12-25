CREATE OR REPLACE FUNCTION {schema}.lease_end(p_now bigint, p_ttl bigint) RETURNS bigint
LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE WHEN p_ttl > {max_time_micros} - p_now THEN NULL ELSE p_now + p_ttl END
$$;

-- The record of an event: its name and its fields, separated by tabs. A NULL field is refused, where concat_ws
-- would drop it and shift every field after it, so that a node could not read the notice.
CREATE OR REPLACE FUNCTION {schema}.notice_record(VARIADIC p_fields text[]) RETURNS text
LANGUAGE plpgsql IMMUTABLE AS $$
BEGIN
    IF array_position(p_fields, NULL) IS NOT NULL THEN
        RAISE EXCEPTION 'the % notice has a NULL field', p_fields[1] USING ERRCODE = 'null_value_not_allowed';
    END IF;
    RETURN array_to_string(p_fields, E'\t');
END
$$;

-- Sends the notice of an event of the Ostrel channel p_channel: the channel's name and p_payload, the event's name and
-- fields, separated by tabs. A Postgres channel carries it, one of a fixed set that the name is hashed into, so that
-- the channels a node listens on never change; the prefix names the deployment, so that deployments of one database
-- never hear each other. NOTIFY delivers it at commit, with the transition that sent it.
CREATE OR REPLACE FUNCTION {schema}.publish_event(p_channel text, p_payload text) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF p_channel IS NULL THEN
        RAISE EXCEPTION 'a notice has a NULL channel' USING ERRCODE = 'null_value_not_allowed';
    END IF;
    IF p_payload IS NULL THEN
        RAISE EXCEPTION 'a notice has a NULL payload' USING ERRCODE = 'null_value_not_allowed';
    END IF;
    PERFORM pg_notify('{notice_prefix}' || ((hashtextextended(p_channel, 0) & 2147483647) % {notice_channels}),
        p_channel || E'\t' || p_payload);
END
$$;

CREATE OR REPLACE FUNCTION {schema}.publish_call_changed(p_call_id text, p_state text) RETURNS void
LANGUAGE sql AS $$
    SELECT {schema}.publish_event('call:' || p_call_id, {schema}.notice_record('CallChanged', p_call_id, p_state))
$$;

CREATE OR REPLACE FUNCTION {schema}.publish_contracts_changed(p_seq bigint) RETURNS void
LANGUAGE sql AS $$
    SELECT {schema}.publish_event('contracts', {schema}.notice_record('ContractsChanged', p_seq::text))
$$;

CREATE OR REPLACE FUNCTION {schema}.publish_membership_changed(p_op text) RETURNS void
LANGUAGE sql AS $$
    SELECT {schema}.publish_event('membership', {schema}.notice_record('MembershipChanged', p_op))
$$;

CREATE OR REPLACE FUNCTION {schema}.publish_enqueued(p_op text, p_group text) RETURNS void
LANGUAGE sql AS $$
    SELECT {schema}.publish_event('queue:' || p_op || ':' || p_group, {schema}.notice_record('Enqueued', p_op, p_group))
$$;

-- The reason comes last, so that a notice reads it to its end, whatever text it holds.
CREATE OR REPLACE FUNCTION {schema}.publish_cancel_attempt(
    p_node_id text, p_call_id text, p_branch text, p_attempt integer, p_reason text
) RETURNS void
LANGUAGE sql AS $$
    SELECT {schema}.publish_event('node:' || p_node_id,
        {schema}.notice_record('CancelAttempt', p_call_id, p_branch, p_attempt::text, p_reason))
$$;

-- Every function takes its locks in the order the ADR "Locks are taken in one written order, and a claim never waits
-- for a call row" writes down: claim, contract sequence, ops, registrations, groups, call keys, call rows, queues.
CREATE OR REPLACE FUNCTION {schema}.lock_ops(p_ops text[], p_exclusive boolean) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    v_key bigint;
BEGIN
    FOR v_key IN
        SELECT DISTINCT hashtextextended('{schema}.op:' || served, 0) AS key FROM unnest(p_ops) AS served ORDER BY key
    LOOP
        IF p_exclusive THEN
            PERFORM pg_advisory_xact_lock(v_key);
        ELSE
            PERFORM pg_advisory_xact_lock_shared(v_key);
        END IF;
    END LOOP;
END
$$;
