local batch = tonumber(ARGV[1])
local index = keys.dedup_expiry()
local due = redis.call('ZRANGEBYSCORE', index, '-inf', digits(backend_now()), 'LIMIT', 0, batch)
local MEMBER_KIND_LENGTH = 7
for _, member in ipairs(due) do
  local name = string.sub(member, MEMBER_KIND_LENGTH + 1)
  if string.sub(member, 1, MEMBER_KIND_LENGTH) == 'record:' then
    redis.call('DEL', keys.dedup(name))
  else
    redis.call('DEL', keys.answer(name))
  end
  redis.call('ZREM', index, member)
end
return {'swept', #due}
