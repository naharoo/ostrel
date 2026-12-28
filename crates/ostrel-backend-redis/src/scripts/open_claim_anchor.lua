local claim, retention = ARGV[1], tonumber(ARGV[2])
local now = backend_now()
local ends = lease_end(now, retention)
if not ends then
  return {'retention_unusable'}
end
local anchor = keys.claim_anchor(claim)
local held = redis.call('HMGET', anchor, 'state', 'shard', 'until')
if held[1] and tonumber(held[3]) > now then
  if held[1] == 'held' then
    return {'held', tonumber(held[2])}
  end
  return {'open'}
end
redis.call('DEL', anchor)
redis.call('HSET', anchor, 'state', 'open', 'until', digits(ends))
set_native_expiry(anchor, ends)
return {'absent'}
