local kind, call_id, branch, number = ARGV[1], ARGV[2], ARGV[3], tonumber(ARGV[4])
local source = {code = ARGV[5], details = details_of(ARGV[6])}
local attempt_executed, reason = ARGV[7], ARGV[8]

local now = backend_now()
local call = load_call(call_id, now)
if not call or call.outcome then
  return {'stale'}
end
local attempts = claimed_attempts(call)
local before = observe(call, attempts)

-- A call none of whose attempts was claimed completes; a running one keeps running with the pending outcome
-- while its attempts stop.
local function end_call(yields_to_cancel)
  if call.state == 'RUNNING' then
    offer_pending(call, attempts, source, yields_to_cancel)
    stop_live_attempts(call, attempts, reason, now)
  else
    complete_call(call, attempts, source, false, now)
  end
  return {'applied', moved_since(call, attempts, before)}
end

if kind == 'deadline' then
  if now < call.deadline or call.deadline_applied then
    return {'stale'}
  end
  if call.state == 'RUNNING' then
    redis.call('HSET', call.key, 'deadline_applied', '1')
    redis.call('ZREM', keys.expiry('CallDeadline'), call_id)
  end
  return end_call(false)
end
if kind == 'fail_call' then
  return end_call(false)
end
-- A queued attempt whose queue expiry has come ends the call, unless the deadline has come too: then the deadline
-- handling decides.
if kind == 'queue_expired' then
  if call.state ~= 'QUEUED' or branch ~= UNICAST or number ~= call.current_attempt or not call.inv then
    return {'stale'}
  end
  local queue_expires_at = tonumber(redis.call('HGET', keys.inv(call.inv), 'expires_at'))
  if not queue_expires_at or now < queue_expires_at or now >= call.deadline then
    return {'stale'}
  end
  complete_call(call, attempts, source, false, now)
  return {'applied', moved_since(call, attempts, before)}
end

-- A waiting call whose wait has ended completes, unless the deadline has come too: then the deadline handling
-- decides.
if kind == 'wait_expired' then
  if call.state ~= 'WAITING' or not call.wait_until or now < call.wait_until or now >= call.deadline then
    return {'stale'}
  end
  complete_call(call, attempts, source, false, now)
  return {'applied', moved_since(call, attempts, before)}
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
  end_attempt_and_call(call, attempts, attempt, ended, ended_by, false, now)
  return {'applied', moved_since(call, attempts, before)}
end

if kind == 'attempt_lost' then
  if now < tonumber(record.lease_expires_at) then
    return {'stale'}
  end
  return end_attempt(source)
end
if kind == 'stop_grace_ended' then
  if not record.stopping or not call.pending or not has_run_out(record.stopping.since, call.stop_grace) then
    return {'stale'}
  end
  return end_attempt(call.pending)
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
  return end_call(true)
end
return redis.error_reply('resolve: unknown resolution ' .. kind)
