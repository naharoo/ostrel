local op, group, holder, lease = ARGV[1], ARGV[2], ARGV[3], tonumber(ARGV[4])
local now = backend_now()
local lapses_at = lease_end(now, lease)
if not lapses_at then
  return {'lease_unusable'}
end
local lock = keys.group_lock(op, group)
local held = redis.call('HMGET', lock, 'holder', 'until')
if held[1] and held[1] ~= holder and tonumber(held[2]) > now then
  return {'refused'}
end
redis.call('HSET', lock, 'holder', holder, 'until', digits(lapses_at))
set_native_expiry(lock, lapses_at)
return {'locked'}
