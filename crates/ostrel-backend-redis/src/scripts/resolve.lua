local kind, call_id, branch, number = ARGV[1], ARGV[2], ARGV[3], tonumber(ARGV[4])
local source = {code = ARGV[5], details = details_of(ARGV[6])}
local attempt_executed, reason = ARGV[7], ARGV[8]
local upon = next_of(ARGV[9], ARGV[10], ARGV[11])

local now = backend_now()
local call = load_call(call_id, now, branch)
if not call or call.outcome then
  return {'stale'}
end
local attempts = claimed_attempts(call)
local before = observe(call, attempts)

-- What the resolution made of the call: of a Broadcast's branch, what it made of the Broadcast.
local function moved()
  if call.dispatched then
    return broadcast_moved(call, attempts, before, now)
  end
  return moved_since(call, attempts, before)
end

-- A call none of whose attempts was claimed completes; a running one keeps running with the pending outcome
-- while its attempts stop.
local function end_call(yields_to_cancel)
  if has_live(attempts) then
    offer_pending(call, attempts, source, yields_to_cancel, kind ~= 'deadline')
    stop_live_attempts(call, attempts, reason ~= '' and reason or source.code, now)
  else
    ends_branch(call, attempts, source, false, now)
  end
  return {'applied', moved()}
end

-- A call that has claimed no attempt backs off for a retry; one running or queued has none to retry.
local function retry_unclaimed()
  if call.state ~= 'ADMITTED' and call.state ~= 'WAITING' and call.state ~= 'BACKOFF' then
    return {'stale'}
  end
  back_off(call, upon.at, source, now)
  return {'applied', moved()}
end

-- The end of a stream: a call that streams and is not ending already ends as a failure of the call does, its attempts
-- stopping for the reason the reaper gave. An idle end applies only while the call's `StreamIdle` entry is the one that
-- came due, due now or held by a claim, so an item that moved it after a reaper claimed it keeps the call going. The
-- entry goes with the end.
if kind == 'stream_idle' or kind == 'stream_interrupted' or kind == 'stream_violated' then
  if call.dispatched or not streams(call.pattern) then
    return {'invalid', 'call ' .. call_id .. ' is not a streaming call, which ' .. kind .. ' resolutions end'}
  end
  if call.pending then
    return {'stale'}
  end
  if kind == 'stream_idle' then
    local due = redis.call('ZSCORE', keys.expiry('StreamIdle'), call_id)
    if not due or (tonumber(due) > now and redis.call('HEXISTS', keys.expiry_holders('StreamIdle'), call_id) == 0) then
      return {'stale'}
    end
  end
  redis.call('ZREM', keys.expiry('StreamIdle'), call_id)
  release_hold('StreamIdle', call_id)
  return end_call(false)
end

if kind == 'deadline' then
  if now < call.deadline or call.deadline_applied then
    return {'stale'}
  end
  if call.dispatched then
    if call.call_state == 'COMPLETED' then
      return {'stale'}
    end
    redis.call('HSET', call.key, 'deadline_applied', '1')
    redis.call('ZREM', keys.expiry('CallDeadline'), call_id)
    local moves = {}
    for _, view in ipairs(branch_views(call, now)) do
      if view.state ~= 'COMPLETED' then
        local view_attempts = claimed_attempts(view)
        local view_before = observe(view, view_attempts)
        local ended = {code = 'DEADLINE_EXCEEDED'}
        if has_live(view_attempts) then
          if yields_at_deadline(view.pending) then
            view.pending = nil
          end
          offer_pending(view, view_attempts, ended, false)
          stop_live_attempts(view, view_attempts, reason, now)
        else
          complete_branch(view, view_attempts, ended, false, now)
        end
        append_moves(moves, moved_since(view, view_attempts, view_before))
      end
    end
    local views = branch_views(call, now)
    local decided = call.decided or decide(call, views, 'INCOMPLETE')
    return {'applied', conclude_broadcast(call, views, decided, now, call.call_state, moves)}
  end
  if call.broadcast then
    source.code = 'INCOMPLETE'
  end
  if has_live(attempts) then
    redis.call('HSET', call.key, 'deadline_applied', '1')
    redis.call('ZREM', keys.expiry('CallDeadline'), call_id)
    if yields_at_deadline(call.pending) then
      call.pending = nil
    end
  end
  return end_call(false)
end
-- The failure of a Broadcast's branch before any claim applies once, as a call's does: to the attempt its branch
-- backs off for, before the deadline. The unicast branch of a call is failed as the call is.
if kind == 'fail_branch' and branch ~= UNICAST then
  if not call.dispatched or call.decided or call.state ~= 'BACKOFF' or number ~= call.current_attempt
    or now >= call.deadline or retry_pending(call, now) then
    return {'stale'}
  end
  if upon.kind == 'retry' then
    return retry_unclaimed()
  end
  return end_call(false)
end
if kind == 'fail_branch' then
  kind = 'fail_call'
end
-- A failure of the call as a whole applies to a running call; a call no attempt of which was claimed is failed
-- by `fail_unclaimed`, which names the attempt.
if kind == 'fail_call' then
  if call.dispatched and branch == UNICAST then
    return {'stale'}
  end
  if branch == '' and (call.dispatched or not has_live(attempts)) then
    return {'stale'}
  end
  if upon.kind == 'retry' then
    return retry_unclaimed()
  end
  return end_call(false)
end
-- The failure of an attempt nobody claimed applies once: to the call's current attempt while the call is admitted,
-- waiting or backing off, and before the deadline, from which the deadline handling decides.
if kind == 'fail_unclaimed' then
  local unclaimed = call.state == 'ADMITTED' or call.state == 'WAITING' or call.state == 'BACKOFF'
  if call.dispatched or not unclaimed or number ~= call.current_attempt or now >= call.deadline then
    return {'stale'}
  end
  if retry_pending(call, now) then
    return {'stale'}
  end
  if call.state == 'WAITING' and call.wait_until and now < call.wait_until and source.code ~= 'INCOMPLETE' then
    return {'stale'}
  end
  if upon.kind == 'retry' then
    return retry_unclaimed()
  end
  return end_call(false)
end
-- A queued attempt whose queue expiry has come ends the call, unless the deadline has come too: then the deadline
-- handling decides.
if kind == 'queue_expired' then
  if call.state ~= 'QUEUED' or number ~= call.current_attempt or not call.inv then
    return {'stale'}
  end
  local queue_expires_at = tonumber(redis.call('HGET', keys.inv(call.inv), 'expires_at'))
  if not queue_expires_at or now < queue_expires_at or now >= call.deadline then
    return {'stale'}
  end
  if upon.kind == 'retry' then
    dequeue(call, source, now)
    back_off(call, upon.at, source, now)
    return {'applied', moved()}
  end
  return end_call(false)
end

-- A queued unicast invocation whose queue expiry has come, and whose deadline has not, moves to the queue of another
-- group as one step: the attempt, its span and the deadline stay, the group it leaves is kept, and its `Queue` entry
-- is due at the new expiry.
if kind == 'reselect' then
  if call.broadcast or call.state ~= 'QUEUED' or number ~= call.current_attempt or not call.inv then
    return {'stale'}
  end
  local left, to, queue_expires_at = call.group, ARGV[12], ARGV[13]
  local expires_at = tonumber(redis.call('HGET', keys.inv(call.inv), 'expires_at'))
  if not expires_at or now < expires_at or now >= call.deadline then
    return {'stale'}
  end
  if left == '*' then
    return {'invalid', 'the invocation waits in the unassigned queue, which belongs to no group'}
  end
  if left == to then
    return {'invalid', 'the invocation already waits in the queue of group ' .. to}
  end
  local passed = decoded(redis.call('HGET', call.key, branch_field(call.branch, 'passed'))) or {}
  table.insert(passed, left)
  redis.call('ZREM', keys.queue(call.op, left), call.inv)
  redis.call('DEL', keys.inv(call.inv))
  local inv_id = string.format('%016.0f', redis.call('INCR', keys.invs_seq()))
  redis.call('HSET', keys.inv(inv_id), 'call_id', call.id, 'branch', call.branch, 'attempt', digits(number),
    'enqueued_at', digits(now), 'expires_at', queue_expires_at, 'avoid_session', '')
  local prefer = redis.call('HMGET', call.key, 'prefer_labels', 'prefer_wait')
  if prefer[1] then
    redis.call('HSET', keys.inv(inv_id), 'prefer_labels', prefer[1], 'prefer_wait', prefer[2])
  end
  redis.call('ZADD', keys.queue(call.op, to), now, inv_id)
  index_queue(call.op, to)
  schedule_expiry('Queue', queue_expires_at, attempt_id(call.id, call.branch, number))
  redis.call('HSET', call.key, branch_field(call.branch, 'inv'), inv_id, branch_field(call.branch, 'group'), to,
    branch_field(call.branch, 'passed'), cjson.encode(passed))
  publish(channels.queue(call.op, to), {event = 'Enqueued', op = call.op, group = to})
  return {'applied', moved()}
end

-- A waiting call whose wait has ended completes, unless the deadline has come too: then the deadline handling
-- decides.
if kind == 'wait_expired' then
  if call.state ~= 'WAITING' or not call.wait_until or now < call.wait_until or now >= call.deadline then
    return {'stale'}
  end
  if upon.kind == 'retry' then
    return retry_unclaimed()
  end
  return end_call(false)
end

local attempt = live_attempt(attempts, branch, number)
if not attempt then
  return {'stale'}
end
local record = attempt.record

-- Whether Backend time has reached `timer` after `from`: never for no timer or one ending beyond the time range.
local function has_run_out(from, timer)
  if not timer then
    return false
  end
  local due = lease_end(tonumber(from), timer)
  return due ~= nil and now >= due
end

local function end_attempt(ended_by)
  local ended = {code = ended_by.code, executed = attempt_executed, details = ended_by.details}
  end_attempt_and_call(call, attempts, attempt, ended, ended_by, false, now, nil, nil, upon)
  return {'applied', moved()}
end

if kind == 'attempt_lost' then
  if now < tonumber(record.lease_expires_at) then
    return {'stale'}
  end
  return end_attempt(source)
end
if kind == 'stop_grace_ended' then
  if not record.stopping or not has_run_out(record.stopping.since, call.stop_grace) then
    return {'stale'}
  end
  return end_attempt(call.pending or stop_grace_outcome(record.stopping.reason))
end
if kind == 'fail_attempt' then
  return end_attempt(source)
end
if kind == 'attempt_timed_out' or kind == 'progress_missed' then
  local timer, from = call.attempt_timeout, record.claimed_at
  if kind == 'progress_missed' then
    timer, from = call.progress_interval, record.progress_from or record.claimed_at
  end
  if record.stopping or not has_run_out(from, timer) then
    return {'stale'}
  end
  if upon.kind == 'stop_retry' then
    stop_one(call, attempt, reason, now)
    back_off(call, upon.at, stop_grace_outcome(reason), now)
    return {'applied', moved()}
  end
  return end_call(true)
end
return redis.error_reply('resolve: unknown resolution ' .. kind)
