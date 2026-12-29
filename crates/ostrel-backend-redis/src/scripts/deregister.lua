local reg_id, channel = ARGV[1], ARGV[2]
local reg = keys.reg(reg_id)
local stored = redis.call('HMGET', reg, 'group', 'ops', 'expires_at')
redis.call('ZREM', keys.regs(), reg_id)
if not stored[1] then
  remove_recorded_members(reg_id)
  unindex_registration(reg_id)
  return {'absent'}
end
unindex_registration(reg_id)
redis.call('DEL', reg, keys.credited(reg_id))
local was_live = tonumber(stored[3]) > backend_now()
for _, op in ipairs(cjson.decode(stored[2])) do
  remove_member(op, stored[1], reg_id)
  if was_live then
    publish(channel, {event = 'MembershipChanged', op = op})
  end
end
if was_live then
  return {'removed'}
end
return {'absent'}
