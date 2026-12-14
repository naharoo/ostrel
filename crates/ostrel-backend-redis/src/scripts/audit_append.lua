local at, action, retention, bound, budget, payload = tonumber(ARGV[1]), ARGV[2], tonumber(ARGV[3]), tonumber(ARGV[4]), tonumber(ARGV[5]), ARGV[6]
local now = backend_now()
if at > now + bound then
  return {'beyond_bound'}
end
local cutoff = now - retention
local stream = keys.audit()
-- An entry's id is the Backend's millisecond when it was appended, which is never before the millisecond of the
-- event it holds, so whatever is older than the cutoff's millisecond is past its retention.
local oldest_kept_ms = math.floor(cutoff / 1000)
if oldest_kept_ms > 0 then
  redis.call('XTRIM', stream, 'MINID', '~', digits(oldest_kept_ms))
end
for _, entry in ipairs(redis.call('XRANGE', stream, '-', '+', 'COUNT', budget)) do
  if tonumber(stream_fields(entry[2]).t) > cutoff then
    break
  end
  redis.call('XDEL', stream, entry[1])
end
redis.call('XADD', stream, '*', 'p', payload, 'a', action, 't', digits(at))
return {'ok'}
