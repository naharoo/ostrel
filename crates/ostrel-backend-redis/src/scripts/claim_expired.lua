local kind, batch, claim_ttl, claim_id = ARGV[1], tonumber(ARGV[2]), tonumber(ARGV[3]), ARGV[4]
-- Whether to answer only what a claim of this id holds, claiming nothing.
local replay = ARGV[5] == '1'
local now = backend_now()
local hidden_until = lease_end(now, claim_ttl)
if not hidden_until then
  return {'beyond_time_range', now}
end
local index, held, holders = keys.expiry(kind), keys.expiry_held(kind), keys.expiry_holders(kind)
-- A hold that has lapsed is no claim any more: the entry is due again, or was removed.
for _, lapsed in ipairs(redis.call('ZRANGEBYSCORE', held, '-inf', digits(now))) do
  redis.call('HDEL', holders, lapsed)
end
redis.call('ZREMRANGEBYSCORE', held, '-inf', digits(now))
local function claim_due()
  local due = redis.call('ZRANGEBYSCORE', index, '-inf', digits(now), 'LIMIT', 0, batch)
  for _, id in ipairs(due) do
    redis.call('ZADD', index, hidden_until, id)
    redis.call('ZADD', held, hidden_until, id)
    redis.call('HSET', holders, id, claim_id)
  end
  return due
end
-- A claim is remembered while its hold lasts, so that its node may repeat or release it; a lapsed one is forgotten, as the entries
-- it held are due again.
local claims = keys.expiry_claims(kind)
for _, lapsed in ipairs(redis.call('ZRANGEBYSCORE', claims, '-inf', digits(now))) do
  redis.call('DEL', keys.expiry_claim(kind, lapsed), keys.expiry_claim_ids(kind, lapsed))
  redis.call('ZREM', claims, lapsed)
end
local record, ids_key = keys.expiry_claim(kind, claim_id), keys.expiry_claim_ids(kind, claim_id)
local stored = redis.call('HMGET', record, 'batch', 'ttl', 'until')
local entries
if stored[1] then
  if tonumber(stored[1]) ~= batch or tonumber(stored[2]) ~= claim_ttl then
    return {'claim_reused'}
  end
  -- Only what the claim still holds: an entry acknowledged, removed, moved or claimed by another claim since is not
  -- its, even when that claim hid it until the same instant.
  entries = {}
  local hidden = tonumber(stored[3])
  for _, id in ipairs(redis.call('SMEMBERS', ids_key)) do
    local due, hold = redis.call('ZSCORE', index, id), redis.call('ZSCORE', held, id)
    if due and hold and tonumber(due) == hidden and tonumber(hold) == hidden
        and redis.call('HGET', holders, id) == claim_id then
      entries[#entries + 1] = id
    end
  end
  table.sort(entries)
  -- A repeat changes nothing: the hold stays where the first claim put it.
  return {'claimed', entries}
end
if replay then
  return {'none'}
end
entries = claim_due()
redis.call('DEL', ids_key)
for _, id in ipairs(entries) do
  redis.call('SADD', ids_key, id)
end
redis.call('HSET', record, 'batch', digits(batch), 'ttl', digits(claim_ttl), 'until', digits(hidden_until))
redis.call('ZADD', claims, hidden_until, claim_id)
-- Both records end with the hold, so a claim nobody claims after leaves nothing behind.
set_native_expiry(record, hidden_until)
set_native_expiry(ids_key, hidden_until)
return {'claimed', entries}
