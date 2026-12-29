local claim, owner, state, shard, retention = ARGV[1], ARGV[2], ARGV[3], ARGV[4], tonumber(ARGV[5])
local now = backend_now()
local anchor = keys.claim_anchor(claim)
local held = redis.call('HMGET', anchor, 'until', 'owner')
if not held[1] or tonumber(held[1]) <= now or held[2] ~= owner then
  return {'ok'}
end
if state == 'absent' then
  redis.call('DEL', anchor)
  return {'ok'}
end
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
