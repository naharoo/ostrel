local call_id = ARGV[1]
local call = keys.call(call_id)
local stored = redis.call('HMGET', call, 'state', 'deadline', 'op')
if not stored[1] then
  return {'stale'}
end
local now = backend_now()
if now < tonumber(stored[2]) or stored[1] == 'COMPLETED' then
  return {'stale'}
end
if stored[1] == 'RUNNING' then
  return {'attempt_running'}
end

local unicast = ''
local branch = redis.call('HMGET', call, branch_field(unicast, 'state'), branch_field(unicast, 'current_attempt'),
  branch_field(unicast, 'inv'), branch_field(unicast, 'group'))
-- An attempt that was dispatched but never claimed still ended with an outcome of its own.
local attempts = 0
if branch[1] ~= 'ADMITTED' and branch[1] ~= 'WAITING' then
  attempts = tonumber(branch[2])
end
if branch[3] then
  redis.call('ZREM', keys.queue(stored[3], branch[4]), branch[3])
  redis.call('DEL', keys.inv(branch[3]))
  redis.call('ZREM', keys.expiry('Queue'), attempt_id(call_id, unicast, tonumber(branch[2])))
  redis.call('HDEL', call, branch_field(unicast, 'inv'), branch_field(unicast, 'group'))
end
local outcome = cjson.encode({code = 'DEADLINE_EXCEEDED', executed = 'NO', attempts = digits(attempts)})
redis.call('HSET', call, 'state', 'COMPLETED', 'outcome', outcome,
  branch_field(unicast, 'state'), 'COMPLETED', branch_field(unicast, 'outcome'), outcome)
redis.call('ZREM', keys.expiry('Dispatch'), call_id)
redis.call('ZREM', keys.expiry('CallDeadline'), call_id)
redis.call('ZREM', keys.calls_active(), call_id)
redis.call('ZADD', keys.calls_done(), now, call_id)
publish_call_changed(call_id, 'COMPLETED')
return {'applied'}
