local after, wanted, action, since, retention, budget, bound = ARGV[1], tonumber(ARGV[2]), ARGV[3], tonumber(ARGV[4]), tonumber(ARGV[5]), tonumber(ARGV[6]), tonumber(ARGV[7])
local cutoff = backend_now() - retention
local stream = keys.audit()
-- An entry's id is the millisecond it was appended in, which is at most the bound before the millisecond of its
-- event, so nothing older than that can match.
local oldest_ms = math.floor(math.max(cutoff, since, 0) / 1000) - math.floor(bound / 1000)
local lower = digits(math.max(oldest_ms, 0)) .. '-0'
local upper = '+'
if after ~= '' then
  upper = '(' .. after
end
local entries = redis.call('XREVRANGE', stream, upper, lower, 'COUNT', budget)
local reply = {''}
for _, entry in ipairs(entries) do
  local fields = stream_fields(entry[2])
  local at = tonumber(fields.t)
  if at > cutoff and at >= since and (action == '' or fields.a == action) then
    table.insert(reply, {entry[1], fields.p})
    if #reply > wanted then
      return reply
    end
  end
end
if #entries == budget then
  reply[1] = entries[#entries][1]
end
return reply
