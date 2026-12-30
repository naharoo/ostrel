local owner = ARGV[1]
local now = backend_now()
for index = 2, ARG_COUNT do
  local held = redis.call('HMGET', keys.op_closure(ARGV[index]), 'owner', 'until')
  if held[1] ~= owner or tonumber(held[2]) <= now then
    return {'open'}
  end
end
return {'closed'}
