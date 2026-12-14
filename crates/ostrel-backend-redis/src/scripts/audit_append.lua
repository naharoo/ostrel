local id, at, action, retention, payload = ARGV[1], tonumber(ARGV[2]), ARGV[3], tonumber(ARGV[4]), ARGV[5]
local cutoff = backend_now() - retention
local stream = keys.audit()
local ids = keys.audit_ids()
redis.call('ZREMRANGEBYSCORE', ids, '-inf', digits(cutoff))
-- An id is in a stream's milliseconds: whatever starts before the cutoff's millisecond ended before the cutoff.
local oldest_kept_ms = math.floor(cutoff / 1000)
if oldest_kept_ms > 0 then
  redis.call('XTRIM', stream, 'MINID', digits(oldest_kept_ms))
end
if redis.call('ZSCORE', ids, id) then
  return {'ok'}
end
-- An event is dated by its sender, a stream's ids never go back, so an event dated before the last one takes the
-- last one's millisecond and keeps its place in the order of appending.
local last_ms = 0
if redis.call('EXISTS', stream) == 1 then
  local info = redis.call('XINFO', 'STREAM', stream)
  for i = 1, #info, 2 do
    if info[i] == 'last-generated-id' then
      last_ms = tonumber(string.match(info[i + 1], '^(%d+)-'))
    end
  end
end
local ms = math.max(math.floor(at / 1000), last_ms)
redis.call('XADD', stream, digits(ms) .. '-*', 'p', payload, 'a', action, 't', digits(at))
redis.call('ZADD', ids, digits(at), id)
return {'ok'}
