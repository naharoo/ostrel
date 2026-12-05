local call_id, branch, group = ARGV[1], ARGV[2], ARGV[3]
local attempt, queue_expires_at = tonumber(ARGV[4]), ARGV[5]
local call = keys.call(call_id)
local stored = redis.call('HMGET', call, 'state', 'op')
if stored[1] ~= 'ADMITTED' and stored[1] ~= 'WAITING' then
  return {'stale'}
end
local op = stored[2]

local now = backend_now()
-- Fixed-width ids sort as they were issued, so invocations enqueued at the same time are taken in order.
local inv_id = string.format('%016.0f', redis.call('INCR', keys.invs_seq()))
redis.call('HSET', keys.inv(inv_id), 'call_id', call_id, 'branch', branch, 'attempt', digits(attempt),
  'enqueued_at', digits(now), 'expires_at', queue_expires_at)
redis.call('ZADD', keys.queue(op, group), now, inv_id)
redis.call('ZADD', keys.expiry('Queue'), queue_expires_at, attempt_id(call_id, branch, attempt))
redis.call('ZREM', keys.expiry('Dispatch'), call_id)
redis.call('ZREM', keys.expiry('Wait'), call_id)
redis.call('HSET', call, 'state', 'QUEUED', branch_field(branch, 'state'), 'QUEUED',
  branch_field(branch, 'current_attempt'), digits(attempt), branch_field(branch, 'inv'), inv_id,
  branch_field(branch, 'group'), group)
publish(channels.queue(op, group), {event = 'Enqueued', op = op, group = group})
publish_call_changed(call_id, 'QUEUED')
return {'applied', {'new', stored[1], 'QUEUED', {}, {}}}
