local batch, channel = tonumber(ARGV[1]), ARGV[2]
local due = redis.call('ZRANGEBYSCORE', keys.regs_expiry(), '-inf', digits(backend_now()), 'LIMIT', 0, batch)
-- Nobody was told when these leases ended, so the sweep announces the membership change of every op.
for _, reg_id in ipairs(due) do
  local membership = redis.call('HGET', keys.regs_membership(), reg_id)
  unindex_registration(reg_id)
  redis.call('ZREM', keys.regs(), reg_id)
  redis.call('DEL', keys.reg(reg_id))
  if membership then
    local group, ops = unpack(cjson.decode(membership))
    for _, op in ipairs(ops) do
      redis.call('ZREM', keys.members(op), registration_member(group, reg_id))
      publish(channel, {event = 'MembershipChanged', op = op})
    end
  end
end
return {'swept', #due}
