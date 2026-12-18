local batch = tonumber(ARGV[1])
local index = keys.dedup_expiry()
local now = backend_now()
local due = redis.call('ZRANGEBYSCORE', index, '-inf', digits(now), 'LIMIT', 0, batch)
local MEMBER_KIND_LENGTH = 7
for _, member in ipairs(due) do
  local name = string.sub(member, MEMBER_KIND_LENGTH + 1)
  if string.sub(member, 1, MEMBER_KIND_LENGTH) == 'record:' then
    redis.call('DEL', keys.dedup(name))
  else
    redis.call('DEL', keys.answer(name))
  end
  redis.call('ZREM', index, member)
end

-- The IN_FLIGHT records are indexed by when they were admitted or last looked at, oldest first. A batch is looked
-- at: the record of a call whose record is gone is deleted, and the record of a call that lives goes to the back
-- of the index, so that a run of live records never hides one that is gone behind them. What the expired records
-- left of the batch is looked at, so a sweep deletes no more than the batch.
local inflight = keys.dedup_inflight()
local gone = 0
local looked_at = batch - #due
if looked_at > 0 then
  for _, name in ipairs(redis.call('ZRANGE', inflight, 0, looked_at - 1)) do
    local held = redis.call('HMGET', keys.dedup(name), 'call_id', 'state')
    if held[2] ~= 'IN_FLIGHT' then
      redis.call('ZREM', inflight, name)
    elseif redis.call('EXISTS', keys.call(held[1])) == 0 then
      redis.call('DEL', keys.dedup(name))
      redis.call('ZREM', inflight, name)
      gone = gone + 1
    else
      redis.call('ZADD', inflight, digits(now), name)
    end
  end
end
return {'swept', #due + gone}
