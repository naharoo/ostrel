local call = keys.call(ARGV[1])
local stored = redis.call('HMGET', call, 'op', 'tenant', 'timeout_ms', 'encrypt', 'dispatch', 'state', 'deadline',
  'cancel', 'progress', 'progress_at', 'outcome', 'decided', 'branches', 'expires_at')
if not stored[1] or has_expired(stored[14], backend_now()) then
  return {'absent'}
end
-- A call admitted before the admission stored these two fields has them in its record only.
if not stored[3] or not stored[4] then
  return {'unprojected'}
end

-- Nothing for no value, else the value's fields.
local function optional(value, fields)
  if not value then
    return {}
  end
  return fields(value)
end

-- The branches of the call: those it was dispatched to, else the one every call is until then.
local names = decoded(stored[13])
local branches = names or {UNICAST}

-- The number of the last attempt a dispatch or a redelivery created, summed over the branches.
local attempts = 0
for _, name in ipairs(branches) do
  local current = tonumber(redis.call('HGET', call, branch_field(name, 'current_attempt'))) or 0
  for number = current, 1, -1 do
    if redis.call('HEXISTS', call, dispatched_field(name, number)) == 1 then
      attempts = attempts + number
      break
    end
  end
end

local unicast = {}
if not names then
  unicast = {outcome_row(decoded(redis.call('HGET', call, branch_field(UNICAST, 'pending'))))}
end
local decided = optional(decoded(stored[12]), function(decided)
  local results = {}
  for _, name in ipairs(names) do
    local fields = redis.call('HMGET', call, 'dec:' .. name, 'decp:' .. name)
    table.insert(results, {name, outcome_row(decoded(fields[1])), fields[2] or ''})
  end
  return {outcome_row(decided.outcome), results}
end)
-- The report as sent, then the Backend time it was recorded at.
local progress = optional(stored[9], function(report)
  return {report, tonumber(stored[10])}
end)
return {'status', stored[1], stored[2], tonumber(stored[3]), tonumber(stored[4]), stored[5] or '', stored[6], tonumber(stored[7]),
  stored[8] and 1 or 0, progress, outcome_row(decoded(stored[11])), unicast, attempts, decided}
