local claim, owner = ARGV[1], ARGV[2]
local lease, retention = tonumber(ARGV[3]), tonumber(ARGV[4])
local now = backend_now()
local ends = lease_end(now, retention)
local lease_ends = lease_end(now, lease)
if not ends or not lease_ends then
  return {'retention_unusable'}
end
local anchor = keys.claim_anchor(claim)
local held = redis.call('HMGET', anchor, 'state', 'shard', 'until', 'owner', 'lease')
local before = {'absent'}
if held[1] and tonumber(held[3]) > now then
  if held[4] and held[4] ~= owner and tonumber(held[5]) > now then
    return {'occupied'}
  end
  if held[1] == 'held' then
    before = {'held', tonumber(held[2])}
  else
    before = {'open'}
  end
end
redis.call('DEL', anchor)
redis.call('HSET', anchor, 'state', 'open', 'owner', owner, 'lease', digits(lease_ends), 'until', digits(ends))
set_native_expiry(anchor, ends)
return before
