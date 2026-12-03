local kind, batch, claim_ttl = ARGV[1], tonumber(ARGV[2]), tonumber(ARGV[3])
local now = backend_now()
local hidden_until = lease_end(now, claim_ttl)
if not hidden_until then
  return {'beyond_time_range', now}
end
local index = keys.expiry(kind)
local due = redis.call('ZRANGEBYSCORE', index, '-inf', digits(now), 'LIMIT', 0, batch)
for _, id in ipairs(due) do
  redis.call('ZADD', index, hidden_until, id)
end
return {'claimed', due}
