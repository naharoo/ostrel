local reg_id, claim_id, invocations = ARGV[1], ARGV[2], tonumber(ARGV[3])
local credited = keys.credited(reg_id)
local reg = keys.reg(reg_id)
if redis.call('HEXISTS', credited, claim_id) == 1 or redis.call('EXISTS', reg) == 0 then
  return {'ok'}
end
redis.call('HINCRBY', reg, 'claimed', invocations)
redis.call('HSET', credited, claim_id, digits(invocations))
set_native_expiry(credited, tonumber(redis.call('HGET', reg, 'expires_at')))
return {'ok'}
