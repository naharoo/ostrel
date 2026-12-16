local node_id, ttl = ARGV[1], tonumber(ARGV[2])
local now = backend_now()
local expires_at = lease_end(now, ttl)
if not expires_at then
  return {'beyond_time_range', now}
end
local lease = keys.sampler()
local held = redis.call('HMGET', lease, 'node', 'expires_at')
if held[1] and held[1] ~= node_id and tonumber(held[2]) > now then
  return {'held_by', held[1]}
end
redis.call('HSET', lease, 'node', node_id, 'expires_at', digits(expires_at))
set_native_expiry(lease, expires_at)
return {'held'}
