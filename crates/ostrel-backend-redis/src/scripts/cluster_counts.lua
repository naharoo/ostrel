local now = backend_now()

-- How many members of each index of the calls in flight one read checks against the other.
local RECONCILE_BATCH = 100

local reconcile = keys.reconcile_in_flight()

-- Drops the members of the index that no call in `calls:active` stands behind, or whose call record is gone, a batch after the member the last
-- read ended on, and wraps to the start once the end of the index has been reached.
local function drop_stale_members()
  local after = redis.call('HGET', reconcile, 'stale_after')
  local from = after and ('(' .. after) or '-'
  local batch = redis.call('ZRANGEBYLEX', keys.calls_by_op(), from, '+', 'LIMIT', 0, RECONCILE_BATCH)
  for _, member in ipairs(batch) do
    local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
    local call_id = separator and string.sub(member, separator + 1)
    if not call_id or not redis.call('ZSCORE', keys.calls_active(), call_id)
      or redis.call('EXISTS', keys.call(call_id)) == 0 then
      redis.call('ZREM', keys.calls_by_op(), member)
    end
  end
  if #batch < RECONCILE_BATCH then
    redis.call('HDEL', reconcile, 'stale_after')
  else
    redis.call('HSET', reconcile, 'stale_after', batch[#batch])
  end
end

-- Indexes the active calls the index lacks, a batch after the cursor the last read ended on.
local function add_missing_members()
  local cursor = redis.call('HGET', reconcile, 'missing_cursor') or '0'
  local scanned = redis.call('ZSCAN', keys.calls_active(), cursor, 'COUNT', RECONCILE_BATCH)
  local members = scanned[2]
  for i = 1, #members, 2 do
    local call_id = members[i]
    local op = redis.call('HGET', keys.call(call_id), 'op')
    if op then
      redis.call('ZADD', keys.calls_by_op(), 'NX', 0, in_flight_member(op, call_id))
    end
  end
  if scanned[1] == '0' then
    redis.call('HDEL', reconcile, 'missing_cursor')
  else
    redis.call('HSET', reconcile, 'missing_cursor', scanned[1])
  end
end

drop_stale_members()
add_missing_members()

-- The calls in flight by op: the members of the index are grouped by their op, which is their prefix.
local in_flight = {}
local member = redis.call('ZRANGEBYLEX', keys.calls_by_op(), '-', '+', 'LIMIT', 0, 1)[1]
while member do
  local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
  if separator then
    local op = string.sub(member, 1, separator - 1)
    local prefix = op .. MEMBER_SEPARATOR
    local past = op .. '\32'
    table.insert(in_flight, {op, redis.call('ZLEXCOUNT', keys.calls_by_op(), '[' .. prefix, '(' .. past)})
    member = redis.call('ZRANGEBYLEX', keys.calls_by_op(), '[' .. past, '+', 'LIMIT', 0, 1)[1]
  else
    member = redis.call('ZRANGEBYLEX', keys.calls_by_op(), '(' .. member, '+', 'LIMIT', 0, 1)[1]
  end
end

local queues = {}
for _, indexed in ipairs(redis.call('SMEMBERS', keys.index_queues())) do
  local separator = string.find(indexed, MEMBER_SEPARATOR, 1, true)
  local op, group = string.sub(indexed, 1, separator - 1), string.sub(indexed, separator + 1)
  local depth = redis.call('ZCARD', keys.queue(op, group))
  if depth == 0 then
    redis.call('SREM', keys.index_queues(), indexed)
  else
    table.insert(queues, {op, group, depth})
  end
end

local registrations = {}
for _, op in ipairs(redis.call('SMEMBERS', keys.index_member_ops())) do
  local members = keys.members(op)
  redis.call('ZREMRANGEBYSCORE', members, '-inf', digits(now))
  local groups, order = {}, {}
  for _, member in ipairs(redis.call('ZRANGE', members, 0, -1)) do
    local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
    local group, reg_id = string.sub(member, 1, separator - 1), string.sub(member, separator + 1)
    local stored = redis.call('HMGET', keys.reg(reg_id), 'group', 'advertised_credits', 'expires_at', 'claimed')
    if stored[1] == group and tonumber(stored[3]) > now then
      if not groups[group] then
        groups[group] = {0, 0}
        table.insert(order, group)
      end
      groups[group][1] = groups[group][1] + 1
      groups[group][2] = groups[group][2] + math.max(tonumber(stored[2]) - tonumber(stored[4] or 0), 0)
    end
  end
  if #order == 0 then
    redis.call('SREM', keys.index_member_ops(), op)
  end
  for _, group in ipairs(order) do
    table.insert(registrations, {op, group, groups[group][1], groups[group][2]})
  end
end

return {'counts', in_flight, queues, registrations}
