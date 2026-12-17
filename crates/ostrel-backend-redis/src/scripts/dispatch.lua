local call_id, branch, group = ARGV[1], ARGV[2], ARGV[3]
local attempt, queue_expires_at, avoid, allowed_groups = tonumber(ARGV[4]), ARGV[5], ARGV[6], ARGV[7]
local mode, collect = ARGV[8], ARGV[9]
local now = backend_now()
local call = load_call(call_id, now)
if not call or now >= call.deadline then
  return {'stale'}
end

if mode == 'one' then
  if call.broadcast then
    return {'invalid', 'call ' .. call_id .. ' is a Broadcast: it takes a Broadcast target or one of its branches'}
  end
  local left = call.state
  if left ~= 'ADMITTED' and left ~= 'WAITING' and not (left == 'BACKOFF' and call.current_attempt == attempt) then
    return {'stale'}
  end
  if retry_pending(call, now) then
    return {'stale'}
  end
  redis.call('ZREM', keys.expiry('Dispatch'), call_id)
  stop_waiting(call_id, call.op)
  cancel_retry(call)
  enqueue_invocation(call, group, attempt, queue_expires_at, now, avoid, allowed_groups, ARGV[10], ARGV[11], ARGV[12])
  -- Kept on the call, for the invocations the Backend queues again (a redelivery, a reselection).
  if ARGV[11] ~= '' then
    redis.call('HSET', call.key, 'prefer_labels', ARGV[11], 'prefer_wait', ARGV[12])
  else
    redis.call('HDEL', call.key, 'prefer_labels', 'prefer_wait')
  end
  return {'applied', moved_call_row('new', left, 'QUEUED', nil, call, {})}
end

if not call.broadcast then
  return {'invalid', 'call ' .. call_id .. ' is unicast: it has no Broadcast target and no branch ' .. branch}
end

if mode == 'broadcast' then
  local left = call.state
  if call.dispatched or (left ~= 'ADMITTED' and left ~= 'WAITING' and not (left == 'BACKOFF' and call.current_attempt == attempt)) then
    return {'stale'}
  end
  if retry_pending(call, now) then
    return {'stale'}
  end
  redis.call('ZREM', keys.expiry('Dispatch'), call_id)
  stop_waiting(call_id, call.op)
  cancel_retry(call)
  local names, spans = {}, {}
  local count = tonumber(ARGV[10])
  for i = 1, count do
    table.insert(names, ARGV[10 + i])
    table.insert(spans, ARGV[10 + count + i])
  end
  redis.call('HSET', call.key, 'branches', cjson.encode(names), 'collect', collect,
    branch_field(UNICAST, 'state'), 'COMPLETED')
  local head_retries = redis.call('HGET', call.key, branch_field(UNICAST, 'retry_log'))
  for index, name in ipairs(names) do
    if index == 1 and head_retries then
      redis.call('HSET', call.key, branch_field(name, 'retry_log'), head_retries)
    end
    local view = {id = call_id, key = call.key, op = call.op, branch = name, dispatched = true,
      current_attempt = attempt, begun = 0}
    redis.call('HSET', call.key, branch_field(name, 'retries'), string.format('%d', attempt - 1), branch_field(name, 'redeliveries'), '0')
    enqueue_invocation(view, name, attempt, queue_expires_at, now, avoid, nil, spans[index])
  end
  redis.call('HSET', call.key, 'state', 'QUEUED')
  publish_call_changed(call_id, 'QUEUED')
  return {'applied', moved_call_row('new', left, 'QUEUED', nil, call, {})}
end

local named = false
for _, name in ipairs(call.names) do
  if name == branch then
    named = true
  end
end
if not named then
  return {'invalid', 'call ' .. call_id .. ' has no branch ' .. branch}
end
if call.decided then
  return {'stale'}
end
local view = load_call(call_id, now, branch)
if view.state ~= 'BACKOFF' or view.current_attempt ~= attempt or retry_pending(view, now) then
  return {'stale'}
end
cancel_retry(view)
enqueue_invocation(view, group, attempt, queue_expires_at, now, avoid, nil, ARGV[10])
local state = derive_state(branch_views(call, now))
if state ~= call.call_state then
  redis.call('HSET', call.key, 'state', state)
  publish_call_changed(call_id, state)
end
return {'applied', moved_call_row('new', call.call_state, state, nil, call, {})}
