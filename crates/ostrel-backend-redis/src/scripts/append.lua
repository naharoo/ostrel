local call_id, direction, kind, seq, payload = ARGV[1], ARGV[2], ARGV[3], tonumber(ARGV[4]), ARGV[5]
local charged = tonumber(ARGV[6])
local now = backend_now()
local served, refusal = stream_call(call_id, direction, now)
if not served then
  return refusal
end
if served.ended then
  return {'closed'}
end
local call = keys.call(call_id)
local f = redis.call('HMGET', call, stream_field(direction, 'gseq'), stream_field(direction, 'gbytes'),
  stream_field(direction, 'last'), stream_field(direction, 'bytes'), stream_field(direction, 'closed'),
  stream_field(direction, 'tail'))
local granted_seq, granted_bytes = tonumber(f[1]) or 0, tonumber(f[2]) or 0
local last, bytes = tonumber(f[3]) or 0, tonumber(f[4]) or 0
-- What the last entry was, so that the same entry sent again is told from another: an item by the digest of its
-- payload, the end marker by itself.
local tail = 'e'
if kind == 'item' then
  tail = 'i' .. redis.sha1hex(payload)
end
if last == seq and f[6] == tail then
  return {'duplicate'}
end
if f[5] == '1' then
  return {'closed'}
end
if seq ~= last + 1 then
  return {'conflict'}
end
local size = 0
if kind == 'item' then
  size = charged
  if seq > granted_seq or bytes + size > granted_bytes then
    return {'no_credit'}
  end
end
local idle_due
if served.idle and served.claimed then
  idle_due = lease_end(now, tonumber(served.idle))
  if not idle_due then
    return {'idle_beyond_time_range'}
  end
end
local id = '0-' .. digits(seq)
if kind == 'item' then
  redis.call('XADD', keys.stream(call_id, direction), id, 'p', payload, 'c', digits(charged))
  redis.call('HSET', call, stream_field(direction, 'last'), digits(seq), stream_field(direction, 'tail'), tail,
    stream_field(direction, 'bytes'), digits(bytes + size))
else
  redis.call('XADD', keys.stream(call_id, direction), id, 'e', '1')
  redis.call('HSET', call, stream_field(direction, 'last'), digits(seq), stream_field(direction, 'tail'), tail,
    stream_field(direction, 'closed'), '1')
end
if idle_due then
  schedule_expiry('StreamIdle', idle_due, call_id)
end
publish(channels.call(call_id), {event = 'StreamActivity', call_id = call_id, direction = direction})
return {'ok'}
