local package, expect_seq, channel, closed_for = ARGV[1], ARGV[2], ARGV[3], ARGV[4]
local contract = keys.contract(package)
local latest = tonumber(redis.call('HGET', contract, 'latest'))
if not latest then
  return {'unknown'}
end
if redis.call('HGET', contract, 'deleted') == '1' then
  return {'unchanged', latest}
end
local refused = refuse_seq(expect_seq)
if refused then
  return refused
end

-- How many members of an op's index of calls in flight one look reads: the members are walked a page after the
-- last one read, so a walk costs its length and not its square.
local USE_BATCH = 100

-- Whether a registration whose lease has not ended serves `op`.
local function is_served(op, now)
  for _, member in ipairs(redis.call('ZRANGEBYSCORE', keys.members(op), '(' .. digits(now), '+inf')) do
    local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
    local group, reg_id = string.sub(member, 1, separator - 1), string.sub(member, separator + 1)
    local stored = redis.call('HMGET', keys.reg(reg_id), 'group', 'expires_at')
    if stored[1] == group and tonumber(stored[2]) > now then
      return true
    end
  end
  return false
end

-- Whether a call of `op` that is not terminal exists. A member of the op's index whose call record is gone is no
-- call, and is removed as it is found.
local function has_open_call(op, now)
  local from, to = '[' .. op .. MEMBER_SEPARATOR, '(' .. op .. '\32'
  while true do
    local batch = redis.call('ZRANGEBYLEX', keys.calls_by_op(), from, to, 'LIMIT', 0, USE_BATCH)
    for _, member in ipairs(batch) do
      local separator = string.find(member, MEMBER_SEPARATOR, 1, true)
      local call_id = string.sub(member, separator + 1)
      if redis.call('EXISTS', keys.call(call_id)) == 0 then
        redis.call('ZREM', keys.calls_by_op(), member)
      elseif holds_slot(call_id, now) then
        return true
      end
    end
    if #batch < USE_BATCH then
      return false
    end
    from = '(' .. batch[#batch]
  end
end

local now = backend_now()
if closed_for ~= '' then
  for i = 5, ARG_COUNT do
    local held = redis.call('HMGET', keys.op_closure(ARGV[i]), 'owner', 'until')
    if held[1] ~= closed_for or tonumber(held[2]) <= now then
      return {'closure_lapsed'}
    end
  end
end
local in_use = {'in_use'}
for i = 5, ARG_COUNT do
  if is_served(ARGV[i], now) or has_open_call(ARGV[i], now) then
    table.insert(in_use, ARGV[i])
  end
end
if #in_use > 1 then
  return in_use
end
for _, revision in ipairs(stored_revisions(contract)) do
  local field = 'rev:' .. digits(revision)
  redis.call('HDEL', contract, field .. ':hash', field .. ':meta')
  redis.call('DEL', keys.contract_blob(package, revision))
end
redis.call('HSET', contract, 'deleted', '1')
local seq = record_contract_change(package, channel)
return {'written', seq, latest}
