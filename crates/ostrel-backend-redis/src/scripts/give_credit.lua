local reg_id, claim_id = ARGV[1], ARGV[2]
local credited = keys.credited(reg_id)
local spent = redis.call('HGET', credited, claim_id)
if not spent then
  return {'ok'}
end
redis.call('HDEL', credited, claim_id)
local reg = keys.reg(reg_id)
if redis.call('EXISTS', reg) == 1 then
  local claimed = tonumber(redis.call('HGET', reg, 'claimed')) or 0
  redis.call('HSET', reg, 'claimed', digits(math.max(0, claimed - tonumber(spent))))
end
return {'ok'}
