local after, wanted, index, op = ARGV[1], tonumber(ARGV[2]), ARGV[3], ARGV[4]
local filters_client, client_id = ARGV[5] == '1', ARGV[6]
local filters_tenant, tenant = ARGV[7] == '1', ARGV[8]
local filters_since, since = ARGV[9] == '1', tonumber(ARGV[10])
local state_count = tonumber(ARGV[11])
local states = {}
for i = 1, state_count do
  states[ARGV[11 + i]] = true
end
local now = backend_now()
local CHUNK = 100

-- The summary row of a live call matching the filter, else nil.
local function listed(call_id)
  local f = redis.call('HMGET', keys.call(call_id), 'op', 'state', 'tenant', 'scope', 'client_id', 'admitted_at',
    'deadline', 'outcome', 'expires_at')
  if not f[1] or has_expired(f[9], now) then
    return nil
  end
  if (op ~= '' and f[1] ~= op) or (filters_client and f[5] ~= client_id) or (filters_tenant and f[3] ~= tenant)
    or (filters_since and tonumber(f[6]) < since) or (state_count > 0 and not states[f[2]]) then
    return nil
  end
  return {call_id, f[1], f[2], f[3], f[4], f[5], tonumber(f[6]), tonumber(f[7]), outcome_row(decoded(f[8]))}
end

local rows = {}
local function take(call_id)
  local row = listed(call_id)
  if row then
    table.insert(rows, row)
  end
  return #rows >= wanted
end

-- Whether `a` sorts before `b` byte by byte, as ZRANGEBYLEX orders; Lua compares strings by the server's locale.
local function precedes(a, b)
  local length = math.min(#a, #b)
  for i = 1, length do
    local x, y = string.byte(a, i), string.byte(b, i)
    if x ~= y then
      return x < y
    end
  end
  return #a < #b
end

-- A listing that is not of one op's waiting calls and matches no completed call reads and orders the calls not
-- completed; a listing of one op's waiting calls reads that op's index alone.
if index == 'active' then
  local call_ids = {}
  for _, call_id in ipairs(redis.call('ZRANGE', keys.calls_active(), 0, -1)) do
    if after == '' or precedes(after, call_id) then
      table.insert(call_ids, call_id)
    end
  end
  table.sort(call_ids, precedes)
  for _, call_id in ipairs(call_ids) do
    if take(call_id) then
      break
    end
  end
  return rows
end

local start = '-'
if after ~= '' then
  start = '(' .. after
end
local offset = 0
-- Every call, or the calls an op has waiting, which `listed` still checks against the filter.
local waiting = index == 'waiting'
local scanned = waiting and keys.calls_waiting(op) or keys.calls()

-- A member of an op's waiting index whose call record is gone is of no use to anyone: nothing else would remove it.
local function forget_gone(call_ids)
  local forgotten = 0
  if waiting then
    for _, call_id in ipairs(call_ids) do
      if redis.call('EXISTS', keys.call(call_id)) == 0 then
        redis.call('ZREM', scanned, call_id)
        forgotten = forgotten + 1
      end
    end
  end
  return forgotten
end

while true do
  local call_ids = redis.call('ZRANGEBYLEX', scanned, start, '+', 'LIMIT', offset, CHUNK)
  if #call_ids == 0 then
    return rows
  end
  local read = {}
  local full = false
  for _, call_id in ipairs(call_ids) do
    table.insert(read, call_id)
    if take(call_id) then
      full = true
      break
    end
  end
  local forgotten = forget_gone(read)
  if full then
    return rows
  end
  offset = offset + CHUNK - forgotten
end
