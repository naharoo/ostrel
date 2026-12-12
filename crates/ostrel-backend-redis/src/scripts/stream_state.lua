local call_id, direction = ARGV[1], ARGV[2]
local served, refusal = stream_call(call_id, direction, backend_now())
if not served then
  return refusal
end
local f = redis.call('HMGET', keys.call(call_id), stream_field(direction, 'gseq'), stream_field(direction, 'gbytes'),
  stream_field(direction, 'last'), stream_field(direction, 'bytes'), stream_field(direction, 'closed'))
local ended, closed = 0, 0
if served.ended then
  ended = 1
end
if f[5] == '1' then
  closed = 1
end
return {'state', tonumber(f[1]) or 0, tonumber(f[2]) or 0, tonumber(f[3]) or 0, tonumber(f[4]) or 0, closed, ended}
