local call_id, retention = ARGV[1], tonumber(ARGV[2])
local now = backend_now()
local stored = redis.call('HMGET', keys.call(call_id), 'state', 'expires_at')
if stored[1] and not has_expired(stored[2], now) then
  return {'exists'}
end
local ends = lease_end(now, retention)
if not ends then
  return {'retention_unusable'}
end
redis.call('SET', keys.fence(call_id), digits(ends))
set_native_expiry(keys.fence(call_id), ends)
return {'fenced'}
