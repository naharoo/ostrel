local kind, claim_id = ARGV[1], ARGV[2]
local index, held, holders = keys.expiry(kind), keys.expiry_held(kind), keys.expiry_holders(kind)
-- An entry is removed only while the claim that acknowledges it holds it, and nothing has moved it since: one another
-- claim took, or a transition moved or created again, has a holder and a time of its own, and its subject still needs it.
for i = 1, tonumber(ARGV[3]) do
  local id = ARGV[3 + i]
  local due, hold = redis.call('ZSCORE', index, id), redis.call('ZSCORE', held, id)
  if due and hold and tonumber(due) == tonumber(hold) and redis.call('HGET', holders, id) == claim_id then
    redis.call('ZREM', index, id)
    release_hold(kind, id)
  end
end
return {'acked'}
