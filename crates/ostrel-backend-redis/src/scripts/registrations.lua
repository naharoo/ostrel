local after, wanted, op, group, node = ARGV[1], tonumber(ARGV[2]), ARGV[3], ARGV[4], ARGV[5]
local now = backend_now()
local CHUNK = 100

local function serves(ops)
  for _, served in ipairs(ops) do
    if served == op then
      return true
    end
  end
  return false
end

-- The listing row of a live registration matching the filter, else nil.
local function listed(reg_id)
  local stored = redis.call('HMGET', keys.reg(reg_id), 'session', 'node', 'group', 'ops', 'capacity',
    'advertised_credits', 'labels', 'lease_ttl', 'expires_at', 'client', 'sdk')
  if not stored[1] or tonumber(stored[9]) <= now then
    return nil
  end
  if group ~= '' and stored[3] ~= group then
    return nil
  end
  if node ~= '' and stored[2] ~= node then
    return nil
  end
  local ops = cjson.decode(stored[4])
  if op ~= '' and not serves(ops) then
    return nil
  end
  local labels = {}
  for name, value in pairs(cjson.decode(stored[7])) do
    table.insert(labels, name)
    table.insert(labels, value)
  end
  return {reg_id, stored[10] or '', stored[1], stored[2], stored[3], ops, tonumber(stored[5]), tonumber(stored[6]),
    labels, tonumber(stored[8]), tonumber(stored[9]), stored[11] or ''}
end

local start = '-'
if after ~= '' then
  start = '(' .. after
end
local rows = {}
local offset = 0
while #rows < wanted do
  local reg_ids = redis.call('ZRANGEBYLEX', keys.regs(), start, '+', 'LIMIT', offset, CHUNK)
  if #reg_ids == 0 then
    break
  end
  for _, reg_id in ipairs(reg_ids) do
    local row = listed(reg_id)
    if row and #rows < wanted then
      table.insert(rows, row)
    end
  end
  offset = offset + CHUNK
end
return rows
