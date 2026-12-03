local call_id, op, init, deadline = ARGV[1], ARGV[2], ARGV[3], ARGV[4]
local dispatch_grace, attempt_timeout, progress_interval, stop_grace = ARGV[5], ARGV[6], ARGV[7], ARGV[8]
local result_retention, tenant, scope, client_id = ARGV[9], ARGV[10], ARGV[11], ARGV[12]
local call = keys.call(call_id)
local now = backend_now()
local admitted = redis.call('HMGET', call, 'init', 'deadline', 'dispatch_grace', 'expires_at')
if admitted[1] and not has_expired(admitted[4], now) then
  return {'exists', admitted[1], tonumber(admitted[2]), tonumber(admitted[3])}
end

local dispatch_due = lease_end(now, tonumber(dispatch_grace))
if not dispatch_due then
  return {'beyond_time_range', now}
end
local unicast = ''
purge_call(call_id)
redis.call('HSET', call, 'op', op, 'init', init, 'admitted_at', digits(now), 'deadline', deadline,
  'dispatch_grace', dispatch_grace, 'result_retention', result_retention, 'state', 'ADMITTED',
  branch_field(unicast, 'state'), 'ADMITTED', branch_field(unicast, 'current_attempt'), '1',
  branch_field(unicast, 'retries'), '0', branch_field(unicast, 'redeliveries'), '0',
  'tenant', tenant, 'scope', scope, 'client_id', client_id)
if attempt_timeout ~= '' then
  redis.call('HSET', call, 'attempt_timeout', attempt_timeout)
end
if progress_interval ~= '' then
  redis.call('HSET', call, 'progress_interval', progress_interval)
end
if stop_grace ~= '' then
  redis.call('HSET', call, 'stop_grace', stop_grace)
end
redis.call('ZADD', keys.expiry('Dispatch'), dispatch_due, call_id)
redis.call('ZADD', keys.expiry('CallDeadline'), deadline, call_id)
redis.call('ZADD', keys.calls_active(), now, call_id)
redis.call('ZADD', keys.calls(), 0, call_id)
return {'admitted'}
