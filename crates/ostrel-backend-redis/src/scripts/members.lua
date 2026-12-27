local now = backend_now()
local op = ARGV[1]
local members = keys.members(op)
redis.call('ZREMRANGEBYSCORE', members, '-inf', digits(now))
local listed = redis.call('ZRANGE', members, 0, -1, 'WITHSCORES')
local registrations = {}
if #listed > 0 then
  local info_key = keys.member_info(op)
  local stored_info = redis.call('HGETALL', info_key)
  local info = {}
  for i = 1, #stored_info, 2 do
    info[stored_info[i]] = stored_info[i + 1]
  end
  for i = 1, #listed, 2 do
    local member, lease_end = listed[i], tonumber(listed[i + 1])
    local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
    local group, reg_id = string.sub(member, 1, separator - 1), string.sub(member, separator + 1)
    local credits, node, written_for
    if info[reg_id] then
      credits, node, written_for = parse_member_info(info[reg_id])
    end
    if written_for ~= lease_end then
      -- No entry, a malformed one, or one written for a lease an earlier build has renewed since: the registration is
      -- the source, and the entry is rewritten.
      credits, node = nil, nil
      local stored = redis.call('HMGET', keys.reg(reg_id), 'group', 'advertised_credits', 'expires_at', 'node')
      if stored[1] == group and tonumber(stored[3]) > now then
        credits, node = tonumber(stored[2]), stored[4]
        redis.call('HSET', info_key, reg_id, member_info(stored[2], node, tonumber(stored[3])))
      end
    end
    if credits then
      table.insert(registrations, {group, credits, 0, node == ARGV[2] and 1 or 0})
    end
  end
end
local running = {}
for _, registration in ipairs(registrations) do
  local group = registration[1]
  if not running[group] then
    running[group] = leased_in_group(op, group, now)
  end
  registration[3] = running[group]
end
return registrations
