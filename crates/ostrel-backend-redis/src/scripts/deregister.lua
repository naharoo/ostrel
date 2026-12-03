local reg_id, channel = ARGV[1], ARGV[2]
local reg = keys.reg(reg_id)
local stored = redis.call('HMGET', reg, 'group', 'ops', 'expires_at')
redis.call('ZREM', keys.regs(), reg_id)
unindex_registration(reg_id)
if not stored[1] then
  return {'ok'}
end
redis.call('DEL', reg)
local was_live = tonumber(stored[3]) > backend_now()
for _, op in ipairs(cjson.decode(stored[2])) do
  redis.call('ZREM', keys.members(op), registration_member(stored[1], reg_id))
  if was_live then
    publish(channel, {event = 'MembershipChanged', op = op})
  end
end
return {'ok'}
