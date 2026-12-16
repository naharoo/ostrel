local call_id, direction, from_seq, max = ARGV[1], ARGV[2], ARGV[3], tonumber(ARGV[4])
local served, refusal = stream_call(call_id, direction, backend_now())
if not served then
  return refusal
end
local stream = keys.stream(call_id, direction)
local first = '0-' .. from_seq
local entries = redis.call('XRANGE', stream, first, '+', 'COUNT', max)
-- What the reader has read past is trimmed: the reader holds it.
redis.call('XTRIM', stream, 'MINID', first)
local items = {'items'}
for _, entry in ipairs(entries) do
  local seq = tonumber(string.match(entry[1], '^0%-(%d+)$'))
  if entry[2][1] == 'p' then
    items[#items + 1] = {seq, 'item', entry[2][2], tonumber(entry[2][4])}
  else
    items[#items + 1] = {seq, 'end', '', 0}
  end
end
return items
