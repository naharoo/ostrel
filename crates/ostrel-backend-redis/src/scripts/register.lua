local reg_id, client, session, node_id, group = ARGV[1], ARGV[2], ARGV[3], ARGV[4], ARGV[5]
local capacity, lease_ttl, channel = ARGV[6], ARGV[7], ARGV[8]
local ops = {}
local op_count = tonumber(ARGV[9])
for i = 1, op_count do
  ops[i] = ARGV[9 + i]
end
local labels_at = 10 + op_count
local labels = {}
for i = 1, tonumber(ARGV[labels_at]) do
  labels[ARGV[labels_at + 2 * i - 1]] = ARGV[labels_at + 2 * i]
end
local sdk = ARGV[labels_at + 2 * tonumber(ARGV[labels_at]) + 1]

local now = backend_now()
local expires_at = lease_end(now, tonumber(lease_ttl))
if not expires_at then
  return {'beyond_time_range', now}
end
local reg = keys.reg(reg_id)
local ops_json = cjson.encode(ops)
local stored = redis.call('HMGET', reg, 'group', 'ops', 'advertised_credits', 'expires_at', 'client', 'claimed')
local advertised_credits, claimed = capacity, 0
local carried_over = false
if stored[1] then
  if tonumber(stored[4]) > now then
    if stored[5] ~= client then
      return {'other_owner'}
    end
    if stored[1] ~= group or stored[2] ~= ops_json then
      return {'redefined'}
    end
    advertised_credits, claimed = stored[3], stored[6] or 0
    carried_over = true
  end
  for _, op in ipairs(cjson.decode(stored[2])) do
    remove_member(op, stored[1], reg_id)
  end
else
  remove_recorded_members(reg_id)
end
if not carried_over then
  redis.call('DEL', keys.credited(reg_id))
end
redis.call('HSET', reg, 'client', client, 'session', session, 'node', node_id, 'group', group, 'ops', ops_json,
  'capacity', capacity, 'advertised_credits', advertised_credits, 'claimed', claimed, 'labels', cjson.encode(labels),
  'lease_ttl', lease_ttl, 'sdk', sdk, 'expires_at', digits(expires_at))
set_native_expiry(reg, expires_at)
redis.call('ZADD', keys.regs(), 0, reg_id)
index_registration(reg_id, group, ops, expires_at)
for _, op in ipairs(ops) do
  redis.call('ZADD', keys.members(op), expires_at, registration_member(group, reg_id))
  redis.call('HSET', keys.member_info(op), reg_id, member_info(advertised_credits, node_id, expires_at))
  publish(channel, {event = 'MembershipChanged', op = op})
end
return {'registered'}
