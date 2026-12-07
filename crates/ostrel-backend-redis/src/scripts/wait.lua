local call_id, until_at, due = ARGV[1], tonumber(ARGV[2]), ARGV[3]

local now = backend_now()
local call = load_call(call_id, now)
if not call or (call.state ~= 'ADMITTED' and call.state ~= 'WAITING') then
  return {'stale'}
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
redis.call('ZADD', keys.expiry('Wait'), due, call_id)
redis.call('ZADD', keys.calls_waiting(call.op), 0, call_id)
if left == 'ADMITTED' then
  publish_call_changed(call_id, 'WAITING')
end
call.state = 'WAITING'
return {'applied', move_row('new', left, call, {})}
