local index, held, holders = keys.expiry(ARGV[1]), keys.expiry_held(ARGV[1]), keys.expiry_holders(ARGV[1])
-- An entry is removed only while the claim that hid it still holds it: one a transition moved or created again
-- since has a time of its own, and its subject still needs it.
for i = 1, tonumber(ARGV[2]) do
  local id = ARGV[2 + i]
  local due, hold = redis.call('ZSCORE', index, id), redis.call('ZSCORE', held, id)
  if due and hold and tonumber(due) == tonumber(hold) then
    redis.call('ZREM', index, id)
    redis.call('ZREM', held, id)
    redis.call('HDEL', holders, id)
  end
end
return {'acked'}
