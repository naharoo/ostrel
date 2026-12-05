local batch = tonumber(ARGV[1])
local now = backend_now()
local rates = redis.call('ZRANGEBYSCORE', keys.quota_rate_expiry(), '-inf', digits(now), 'LIMIT', 0, batch)
for _, rate in ipairs(rates) do
  redis.call('DEL', keys.quota_rate(rate))
  redis.call('ZREM', keys.quota_rate_expiry(), rate)
end
local swept = #rates
if swept < batch then
  local indexed = redis.call('ZRANGE', keys.quota_slots_index(), 0, batch - swept - 1)
  for _, slots in ipairs(indexed) do
    local held, pruned = prune_slots(slots, now)
    swept = swept + pruned
    if held > 0 then
      redis.call('ZADD', keys.quota_slots_index(), now, slots)
    end
  end
end
return {'swept', swept}
