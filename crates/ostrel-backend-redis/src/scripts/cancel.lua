local selector, target, reason, by = ARGV[1], ARGV[2], ARGV[3], ARGV[4]
local cancelled = {code = ARGV[5]}

local now = backend_now()
local call_id = target
if selector == 'record' then
  local held = live_dedup(target, now)
  if not held then
    return {'not_found'}
  end
  call_id = held.call_id
end
local call = load_call(call_id, now)
if not call then
  return {'not_found'}
end
if call.dispatched then
  if call.decided then
    return {'finished', call_id, outcome_row(call.decided.outcome), broadcast_standing(call, {})}
  end
  redis.call('HSET', call.key, 'cancel', cjson.encode({requested_at = digits(now), reason = reason, by = by}))
  local moves = {}
  for _, view in ipairs(branch_views(call, now)) do
    if view.state ~= 'COMPLETED' then
      local attempts = claimed_attempts(view)
      local before = observe(view, attempts)
      if has_live(attempts) then
        offer_pending(view, attempts, cancelled, false)
        stop_live_attempts(view, attempts, reason, now)
      else
        complete_branch(view, attempts, cancelled, false, now)
      end
      append_moves(moves, moved_since(view, attempts, before))
    end
  end
  local views = branch_views(call, now)
  local decided = decide(call, views, 'CANCELLED')
  local moved = conclude_broadcast(call, views, decided, now, call.call_state, moves)
  if call.outcome then
    return {'finished', call_id, outcome_row(call.outcome), moved}
  end
  return {'stopping', call_id, moved}
end
if call.outcome then
  return {'finished', call_id, outcome_row(call.outcome), replayed(call, {}, function() return false end)}
end
local attempts = claimed_attempts(call)
local running = has_live(attempts)
if running and call.cancelled then
  return {'stopping', call_id, replayed(call, attempts, function(attempt) return not attempt.record.ended_at end)}
end
local before = observe(call, attempts)
redis.call('HSET', call.key, 'cancel', cjson.encode({requested_at = digits(now), reason = reason, by = by}))
if not running then
  local outcome = complete_call(call, attempts, cancelled, false, now)
  return {'finished', call_id, outcome_row(outcome), moved_since(call, attempts, before)}
end
local stopper = cancelled
if call.pending and call.pending.yields_to_cancel then
  call.pending = nil
  if now >= call.deadline then
    stopper = {code = 'DEADLINE_EXCEEDED'}
  end
end
offer_pending(call, attempts, stopper, false)
stop_live_attempts(call, attempts, reason, now)
return {'stopping', call_id, moved_since(call, attempts, before)}
