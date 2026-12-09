local kind, claim_id = ARGV[1], ARGV[2]
local now = backend_now()
local claims = keys.expiry_claims(kind)
local record, ids_key = keys.expiry_claim(kind, claim_id), keys.expiry_claim_ids(kind, claim_id)
local hidden = redis.call('HGET', record, 'until')
if not hidden then
  return {'released'}
end
-- A lapsed hold has nothing to release: its entries are due already.
if tonumber(hidden) > now then
  local index, held, holders = keys.expiry(kind), keys.expiry_held(kind), keys.expiry_holders(kind)
  for _, id in ipairs(redis.call('SMEMBERS', ids_key)) do
    local due, hold = redis.call('ZSCORE', index, id), redis.call('ZSCORE', held, id)
    if due and hold and tonumber(due) == tonumber(hidden) and tonumber(hold) == tonumber(hidden)
        and redis.call('HGET', holders, id) == claim_id then
      redis.call('ZADD', index, digits(now), id)
      redis.call('ZREM', held, id)
      redis.call('HDEL', holders, id)
    end
  end
end
redis.call('DEL', record, ids_key)
redis.call('ZREM', claims, claim_id)
return {'released'}
