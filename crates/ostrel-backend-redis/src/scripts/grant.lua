local call_id, direction, granted_seq, granted_bytes = ARGV[1], ARGV[2], tonumber(ARGV[3]), tonumber(ARGV[4])
local served, refusal = stream_call(call_id, direction, backend_now())
if not served then
  return refusal
end
if served.ended then
  return {'ok'}
end
local call = keys.call(call_id)
local seq_field, bytes_field = stream_field(direction, 'gseq'), stream_field(direction, 'gbytes')
local held = redis.call('HMGET', call, seq_field, bytes_field)
redis.call('HSET', call, seq_field, digits(math.max(tonumber(held[1]) or 0, granted_seq)), bytes_field,
  digits(math.max(tonumber(held[2]) or 0, granted_bytes)))
publish(channels.call(call_id), {event = 'StreamActivity', call_id = call_id, direction = direction})
return {'ok'}
