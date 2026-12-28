local session = ARGV[1]
local count = tonumber(ARGV[2])
local now = backend_now()

-- Every lease is computed before any is written, so a lease that cannot be represented changes nothing.
local renewals = {}
for i = 1, count do
  local reg_id, advertised_credits = ARGV[1 + 2 * i], ARGV[2 + 2 * i]
  local stored = redis.call('HMGET', keys.reg(reg_id), 'session', 'expires_at', 'lease_ttl', 'group', 'ops', 'node')
  if stored[1] == session and tonumber(stored[2]) > now then
    local lease_ttl = tonumber(stored[3])
    local expires_at = lease_end(now, lease_ttl)
    if not expires_at then
      return {'beyond_time_range', now, lease_ttl}
    end
    renewals[i] = {reg_id, advertised_credits, expires_at, stored[4], stored[5], stored[6]}
  else
    renewals[i] = false
  end
end

local leases = {}
for i = 1, count do
  local renewal = renewals[i]
  if renewal then
    local reg_id, expires_at = renewal[1], renewal[3]
    local reg = keys.reg(reg_id)
    redis.call('DEL', keys.credited(reg_id))
    redis.call('HSET', reg, 'advertised_credits', renewal[2], 'claimed', 0, 'expires_at', digits(expires_at))
    set_native_expiry(reg, expires_at)
    local ops = cjson.decode(renewal[5])
    index_registration(reg_id, renewal[4], ops, expires_at)
    for _, op in ipairs(ops) do
      redis.call('ZADD', keys.members(op), expires_at, registration_member(renewal[4], reg_id))
      redis.call('HSET', keys.member_info(op), reg_id, member_info(renewal[2], renewal[6], expires_at))
    end
    leases[i] = {'ok', expires_at}
  else
    leases[i] = {'gone'}
  end
end
return {'renewed', leases}
