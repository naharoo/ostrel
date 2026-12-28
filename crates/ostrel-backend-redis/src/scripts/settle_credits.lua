local reg_id, claim_id, invocations = ARGV[1], ARGV[2], tonumber(ARGV[3])
local credited = keys.credited(reg_id)
local counted = tonumber(redis.call('HGET', credited, claim_id))
local reg = keys.reg(reg_id)
if not counted or counted <= invocations or redis.call('EXISTS', reg) == 0 then
  return {'ok'}
end
local claimed = tonumber(redis.call('HGET', reg, 'claimed')) or 0
redis.call('HSET', reg, 'claimed', digits(math.max(0, claimed - (counted - invocations))))
redis.call('HSET', credited, claim_id, digits(invocations))
return {'ok'}
