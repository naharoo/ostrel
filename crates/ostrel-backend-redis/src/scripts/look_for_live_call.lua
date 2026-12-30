local op, after, limit = ARGV[1], ARGV[2], tonumber(ARGV[3])
local now = backend_now()
local from = '[' .. op .. MEMBER_SEPARATOR
if after ~= '' then
  from = '(' .. in_flight_member(op, after)
end
local batch = redis.call('ZRANGEBYLEX', keys.calls_by_op(), from, '(' .. op .. '\32', 'LIMIT', 0, limit + 1)
local last
for index = 1, math.min(#batch, limit) do
  local member = batch[index]
  local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
  local call_id = string.sub(member, separator + 1)
  if redis.call('EXISTS', keys.call(call_id)) == 0 then
    redis.call('ZREM', keys.calls_by_op(), member)
  elseif holds_slot(call_id, now) then
    return {'found'}
  end
  last = call_id
end
if #batch > limit then
  return {'more', last}
end
return {'clear'}
