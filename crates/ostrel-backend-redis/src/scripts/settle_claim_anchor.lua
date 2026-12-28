local claim, state, shard, retention = ARGV[1], ARGV[2], ARGV[3], tonumber(ARGV[4])
local anchor = keys.claim_anchor(claim)
if state == 'absent' then
  redis.call('DEL', anchor)
  return {'ok'}
end
local now = backend_now()
local ends = lease_end(now, retention)
if not ends then
  return {'retention_unusable'}
end
redis.call('DEL', anchor)
if state == 'held' then
  redis.call('HSET', anchor, 'state', 'held', 'shard', shard, 'until', digits(ends))
else
  redis.call('HSET', anchor, 'state', 'open', 'until', digits(ends))
end
set_native_expiry(anchor, ends)
return {'ok'}
