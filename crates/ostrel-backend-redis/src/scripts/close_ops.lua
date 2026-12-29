local owner, lease = ARGV[1], tonumber(ARGV[2])
local now = backend_now()
local ends = lease_end(now, lease)
if not ends then
  return {'lease_unusable'}
end
for index = 3, ARG_COUNT do
  local held = redis.call('HMGET', keys.op_closure(ARGV[index]), 'owner', 'until')
  if held[1] and held[1] ~= owner and tonumber(held[2]) > now then
    return {'occupied'}
  end
end
for index = 3, ARG_COUNT do
  local closure = keys.op_closure(ARGV[index])
  redis.call('HSET', closure, 'owner', owner, 'until', digits(ends))
  set_native_expiry(closure, ends)
end
return {'closed'}
