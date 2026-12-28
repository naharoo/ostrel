local claim_key = keys.claim(claim_id)
local request = cjson.encode({'dispatch_and_claim', call_id, reg_id, session, node_id, ARGV[17]})
local earlier = redis.call('GET', claim_key)
if earlier then
  local claim = cjson.decode(earlier)
  if now - tonumber(claim.claimed_at) < replay_window then
    if claim.request ~= request then
      return {'reused'}
    end
    local replayed = load_call(call_id, now)
    if not replayed then
      return {'dispatched', 'call_not_admitted', 'stale'}
    end
    local attempt_row = claim.attempts[1]
    return {'claimed', moved_call_row('replay', replayed.state, replayed.state, nil, replayed, {}),
      tonumber(claim.lease_expires_at), invocation_row(attempt_row[1], attempt_row[2], tonumber(attempt_row[3]))}
  end
end

local call = load_call(call_id, now)
if not call or now >= call.deadline then
  return {'dispatched', 'call_not_admitted', 'stale'}
end
if room then
  local limits = redis.call('HGET', keys.call(call_id), 'group_limits')
  if limits then
    local decoded_limits = cjson.decode(limits)
    local limit = decoded_limits.d
    if decoded_limits.g and decoded_limits.g[group] then
      limit = decoded_limits.g[group]
    end
    if limit ~= nil and room[call.op .. MEMBER_SEPARATOR .. group] == nil then
      return {'wanting', call.op, group}
    end
  end
end
if call.broadcast then
  return {'invalid', 'call ' .. call_id .. ' is a Broadcast: it takes a Broadcast target or one of its branches'}
end
if retry_pending(call, now) then
  return {'dispatched', 'call_not_admitted', 'stale'}
end

-- A registration the Backend still holds names the group and the ops it serves, whoever holds it and whether or
-- not its lease has ended, so a step meant for another group or op is refused whatever the call is in.
local serves_op = false
if registration[3] then
  if registration[3] ~= group then
    return {'invalid', 'registration ' .. reg_id .. ' is of group ' .. registration[3] .. ', and call ' .. call_id ..
      ' is dispatched to group ' .. group}
  end
  for _, op in ipairs(cjson.decode(registration[4])) do
    if op == call.op then
      serves_op = true
    end
  end
  if not serves_op then
    return {'invalid', 'registration ' .. reg_id .. ' does not serve op ' .. call.op .. ' of call ' .. call_id}
  end
end

local left = call.state
if left ~= 'ADMITTED' and left ~= 'WAITING' and not (left == 'BACKOFF' and call.current_attempt == attempt) then
  return {'dispatched', 'call_not_admitted', 'stale'}
end

local function only_dispatched(because)
  leave_for_dispatch(call, prefer_labels, prefer_wait)
  enqueue_invocation(call, group, attempt, queue_expires_at, now, avoid, '', span, prefer_labels, prefer_wait)
  return {'dispatched', because, 'applied', moved_call_row('new', left, 'QUEUED', nil, call, {})}
end

if left ~= 'ADMITTED' then
  return only_dispatched('call_not_admitted')
end
if registration[1] ~= session or not registration[2] or tonumber(registration[2]) <= now then
  return only_dispatched('registration_not_live')
end
if credit == 'exhausted' then
  return only_dispatched('no_credits')
end
if credit == '' then
  local credits = redis.call('HMGET', keys.reg(reg_id), 'advertised_credits', 'claimed')
  if (tonumber(credits[1]) or 0) - (tonumber(credits[2]) or 0) <= 0 then
    return only_dispatched('no_credits')
  end
end
if not has_room(call.op, call_id) then
  return only_dispatched('group_at_limit')
end
if tonumber(queue_expires_at) <= now then
  return only_dispatched('queue_expired')
end
-- The invocation as it would be queued, to ask whether its claimer is kept from it as a claim would be.
local invocation = {call_id, UNICAST, attempt, queue_expires_at, avoid, digits(now), '', prefer_labels, prefer_wait}
if is_avoided(invocation) or is_deferred(invocation) then
  return only_dispatched('kept_from_the_registration')
end
-- Whether an older invocation of any op the registration serves waits, as a claim of it would take it first.
for _, op in ipairs(cjson.decode(registration[4])) do
  local own, unassigned = claimable_head(op, group), claimable_head(op, '*')
  local own_scan, unassigned_scan = scans[keys.queue(op, group)], scans[keys.queue(op, '*')]
  if own or unassigned or own_scan.reading == 'bound' or unassigned_scan.reading == 'bound' then
    return only_dispatched('older_invocation_waits')
  end
end

leave_for_dispatch(call, prefer_labels, prefer_wait)
record_dispatch(call, attempt, now, span)
start_attempt({call_id = call_id, branch = UNICAST, attempt = attempt, op = call.op}, group, cjson.decode(registration[5]))
redis.call('HINCRBY', keys.reg(reg_id), 'claimed', 1)
redis.call('SET', claim_key, cjson.encode({request = request, claimed_at = digits(now),
  lease_expires_at = digits(lease_expires_at), attempts = claimed, continuation = '', passed_over = false}))
set_native_expiry(claim_key, now + replay_window)
return {'claimed', moved_call_row('new', 'ADMITTED', 'RUNNING', nil, call, {}), lease_expires_at, rows[1]}
