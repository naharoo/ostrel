-- Each entry of the batch is sent as this many arguments, after the count of entries.
local ENTRY_ARGS = 3
local count = tonumber(ARGV[1])
local now = backend_now()

-- Makes the wait of one entry. Each entry is its own step: it sees the calls as the entries before it left them,
-- and what it answers is the state its own step left.
local function wait(call_id, until_at, due)
  local call = load_call(call_id, now)
  if not call then
    return {'stale', ''}
  end
  if call.state ~= 'ADMITTED' and call.state ~= 'WAITING' then
    return {'stale', call.state}
  end
  if until_at > call.deadline then
    return {'beyond_deadline', call.deadline}
  end

  local stored = redis.call('HMGET', call.key, 'wait_until', 'wait_due')
  if call.state == 'WAITING' and stored[1] == digits(until_at) and stored[2] == due then
    return {'applied', replayed(call, {}, function() return false end)}
  end

  local left = call.state
  redis.call('HSET', call.key, 'state', 'WAITING', branch_field(UNICAST, 'state'), 'WAITING',
    'wait_until', digits(until_at), 'wait_due', due)
  redis.call('ZREM', keys.expiry('Dispatch'), call_id)
  schedule_expiry('Wait', due, call_id)
  redis.call('ZADD', keys.calls_waiting(call.op), 0, call_id)
  if left == 'ADMITTED' then
    publish_call_changed(call_id, 'WAITING')
  end
  call.state = 'WAITING'
  return {'applied', move_row('new', left, call, {})}
end

local answers = {}
for i = 1, count do
  local base = 1 + (i - 1) * ENTRY_ARGS
  answers[i] = wait(ARGV[base + 1], tonumber(ARGV[base + 2]), ARGV[base + 3])
end
return {'waited', answers}
