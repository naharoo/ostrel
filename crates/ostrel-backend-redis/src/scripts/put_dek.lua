local dek_id, expires_at, payload = ARGV[1], tonumber(ARGV[2]), ARGV[3]
local now = backend_now()
if expires_at <= now then
  return {'not_in_the_future'}
end
local dek = keys.dek(dek_id)
local held_until = tonumber(redis.call('HGET', dek, 'expires_at'))
if held_until and held_until > now then
  return {'ok'}
end
redis.call('HSET', dek, 'payload', payload, 'expires_at', digits(expires_at))
set_native_expiry(dek, expires_at)
return {'ok'}
