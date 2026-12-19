local now = backend_now()
local members = keys.members(ARGV[1])
redis.call('ZREMRANGEBYSCORE', members, '-inf', digits(now))
local registrations = {}
for _, member in ipairs(redis.call('ZRANGE', members, 0, -1)) do
  local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
  local group, reg_id = string.sub(member, 1, separator - 1), string.sub(member, separator + 1)
  local stored = redis.call('HMGET', keys.reg(reg_id), 'group', 'advertised_credits', 'expires_at', 'node')
  if stored[1] == group and tonumber(stored[3]) > now then
    table.insert(registrations, {group, tonumber(stored[2]), 0, stored[4] == ARGV[2] and 1 or 0})
  end
end
local running = {}
for _, registration in ipairs(registrations) do
  local group = registration[1]
  if not running[group] then
    running[group] = leased_in_group(ARGV[1], group, now)
  end
  registration[3] = running[group]
end
return registrations
