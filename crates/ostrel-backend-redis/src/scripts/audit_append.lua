local at, action, retention, bound, budget, payload = tonumber(ARGV[1]), ARGV[2], tonumber(ARGV[3]), tonumber(ARGV[4]), tonumber(ARGV[5]), ARGV[6]
local now = backend_now()
if at > now + bound then
  return {'beyond_bound'}
end
local cutoff = now - retention
local stream = keys.audit()
-- An entry's id is the Backend's millisecond when it was appended, which is at most the future bound before the
-- millisecond of the event it holds, so nothing older than that bound before the cutoff is past its retention.
local oldest_kept_ms = math.floor((cutoff - bound) / 1000)
if oldest_kept_ms > 0 then
  redis.call('XTRIM', stream, 'MINID', '~', digits(oldest_kept_ms))
end
for _, entry in ipairs(redis.call('XRANGE', stream, '-', '+', 'COUNT', budget)) do
  if tonumber(stream_fields(entry[2]).t) > cutoff then
    break
  end
  redis.call('XDEL', stream, entry[1])
end
-- The id's millisecond is the Backend's, never before the last entry's, so ids follow Backend time and stay
-- ordered where a Backend's time is injected.
local id_ms = math.floor(now / 1000)
local last = redis.call('XREVRANGE', stream, '+', '-', 'COUNT', 1)
if last[1] then
  id_ms = math.max(id_ms, tonumber(string.match(last[1][1], '^(%d+)-')))
end
redis.call('XADD', stream, digits(id_ms) .. '-*', 'p', payload, 'a', action, 't', digits(at))
return {'ok'}
