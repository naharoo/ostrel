local call_id, reason, by = ARGV[1], ARGV[2], ARGV[3]
local cancelled = {code = ARGV[4]}

local now = backend_now()
local call = load_call(call_id, now)
if not call then
  return {'not_found'}
end
if call.outcome then
  return {'finished', outcome_row(call.outcome), replayed(call, {}, function() return false end)}
end
local running = call.state == 'RUNNING'
local attempts = claimed_attempts(call)
if running and call.cancelled then
  return {'stopping', replayed(call, attempts, function(attempt) return not attempt.record.ended_at end)}
end
local before = observe(call, attempts)
redis.call('HSET', call.key, 'cancel', cjson.encode({requested_at = digits(now), reason = reason, by = by}))
if not running then
  local outcome = complete_call(call, attempts, cancelled, false, now)
  return {'finished', outcome_row(outcome), moved_since(call, attempts, before)}
end
if call.pending and call.pending.yields_to_cancel then
  call.pending = nil
end
offer_pending(call, attempts, cancelled, false)
stop_live_attempts(call, attempts, reason, now)
return {'stopping', moved_since(call, attempts, before)}
