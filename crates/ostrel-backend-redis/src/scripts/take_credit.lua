local reg_id, session, claim_id = ARGV[1], ARGV[2], ARGV[3]
local now = backend_now()
local reg = keys.reg(reg_id)
local stored = redis.call('HMGET', reg, 'session', 'expires_at', 'advertised_credits', 'claimed')
if stored[1] ~= session or not stored[2] or tonumber(stored[2]) <= now then
  return {'registration_not_live'}
end
local credited = keys.credited(reg_id)
if redis.call('HEXISTS', credited, claim_id) == 1 then
  return {'held'}
end
if (tonumber(stored[3]) or 0) - (tonumber(stored[4]) or 0) <= 0 then
  return {'no_credits'}
end
redis.call('HINCRBY', reg, 'claimed', 1)
redis.call('HSET', credited, claim_id, 1)
set_native_expiry(credited, tonumber(stored[2]))
return {'taken'}
