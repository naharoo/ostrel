local call_id, branch, group = ARGV[1], ARGV[2], ARGV[3]
local attempt, queue_expires_at, avoid, allowed_groups = tonumber(ARGV[4]), ARGV[5], ARGV[6], ARGV[7]
local now = backend_now()
local call = load_call(call_id, now)
if not call then
  return {'stale'}
end
local left = call.state
if left ~= 'ADMITTED' and left ~= 'WAITING' and not (left == 'BACKOFF' and call.current_attempt == attempt) then
  return {'stale'}
end

redis.call('ZREM', keys.expiry('Dispatch'), call_id)
redis.call('ZREM', keys.expiry('Wait'), call_id)
cancel_retry(call)
enqueue_invocation(call, group, attempt, queue_expires_at, now, avoid, allowed_groups)
return {'applied', {'new', left, 'QUEUED', {}, {}}}
