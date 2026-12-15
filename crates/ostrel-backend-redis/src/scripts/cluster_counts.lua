local now = backend_now()

local in_flight = {}
local counted = redis.call('HGETALL', keys.count_in_flight())
for i = 1, #counted, 2 do
  table.insert(in_flight, {counted[i], tonumber(counted[i + 1])})
end

local queues = {}
for _, indexed in ipairs(redis.call('SMEMBERS', keys.index_queues())) do
  local separator = string.find(indexed, MEMBER_SEPARATOR, 1, true)
  local op, group = string.sub(indexed, 1, separator - 1), string.sub(indexed, separator + 1)
  local depth = redis.call('ZCARD', keys.queue(op, group))
  if depth == 0 then
    redis.call('SREM', keys.index_queues(), indexed)
  else
    table.insert(queues, {op, group, depth})
  end
end

local registrations = {}
for _, op in ipairs(redis.call('SMEMBERS', keys.index_member_ops())) do
  local members = keys.members(op)
  redis.call('ZREMRANGEBYSCORE', members, '-inf', digits(now))
  local groups, order = {}, {}
  for _, member in ipairs(redis.call('ZRANGE', members, 0, -1)) do
    local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
    local group, reg_id = string.sub(member, 1, separator - 1), string.sub(member, separator + 1)
    local stored = redis.call('HMGET', keys.reg(reg_id), 'group', 'advertised_credits', 'expires_at')
    if stored[1] == group and tonumber(stored[3]) > now then
      if not groups[group] then
        groups[group] = {0, 0}
        table.insert(order, group)
      end
      groups[group][1] = groups[group][1] + 1
      groups[group][2] = groups[group][2] + tonumber(stored[2])
    end
  end
  if #order == 0 then
    redis.call('SREM', keys.index_member_ops(), op)
  end
  for _, group in ipairs(order) do
    table.insert(registrations, {op, group, groups[group][1], groups[group][2]})
  end
end

return {'counts', in_flight, queues, registrations}
