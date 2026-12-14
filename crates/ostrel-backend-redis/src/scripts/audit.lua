local after, wanted, action, since, retention = ARGV[1], tonumber(ARGV[2]), ARGV[3], tonumber(ARGV[4]), tonumber(ARGV[5])
local cutoff = backend_now() - retention
local CHUNK = 100
local stream = keys.audit()
local lower = digits(math.max(math.floor(cutoff / 1000), 0)) .. '-0'
local upper = '+'
if after ~= '' then
  upper = '(' .. after
end
local rows = {}
while #rows < wanted do
  local entries = redis.call('XREVRANGE', stream, upper, lower, 'COUNT', CHUNK)
  for _, entry in ipairs(entries) do
    local fields = stream_fields(entry[2])
    local at = tonumber(fields.t)
    if at > cutoff and at >= since and (action == '' or fields.a == action) then
      table.insert(rows, {entry[1], fields.p})
      if #rows >= wanted then
        break
      end
    end
  end
  if #entries < CHUNK then
    break
  end
  upper = '(' .. entries[#entries][1]
end
return rows
