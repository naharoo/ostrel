local kind, name, hex = ARGV[1], ARGV[2], ARGV[3]
local first, second = tonumber(ARGV[4]), tonumber(ARGV[5])
local holder, request, lease = ARGV[6], ARGV[7], tonumber(ARGV[8])
local now = backend_now()
local lapses_at = lease_end(now, lease)
if not lapses_at then
  return {'lease_unusable'}
end

local function attach(hash, hold)
  local requested = false
  for _, held in ipairs(hold.requests) do
    if held == request then
      requested = true
    end
  end
  if not requested then
    table.insert(hold.requests, request)
  end
  hold.lapses_at = math.max(hold.lapses_at, lapses_at)
  redis.call('HSET', hash, holder, encode_hold(hold))
end

if kind == 'rate' then
  local holds = keys.resv_rates(hex)
  local flat = redis.call('HGETALL', holds)
  for i = 1, #flat, 2 do
    if decode_hold(flat[i + 1]).lapses_at <= now then
      redis.call('HDEL', holds, flat[i])
    end
  end
  local value = redis.call('HGET', holds, holder)
  if value then
    local hold = decode_hold(value)
    attach(holds, hold)
    set_native_expiry(holds, math.max(hold.lapses_at, lapses_at))
    return {'taken'}
  end
  local taken, throttled = check_rates({{kind = 'rate', name = name, key = hex, first = first, second = second}}, now)
  if throttled then
    return {'refused', throttled[3], {}, {}}
  end
  local stored = redis.call('GET', keys.quota_rate(hex))
  consume_rates(taken)
  local hold = {confirmed = false, lapses_at = lapses_at, before = stored and tonumber(stored) or nil,
    after = taken[1][2], requests = {request}}
  redis.call('HSET', holds, holder, encode_hold(hold))
  set_native_expiry(holds, lapses_at)
  return {'taken'}
end

local holds = keys.resv_slots(hex)
local value = redis.call('HGET', holds, holder)
if value then
  attach(holds, decode_hold(value))
  return {'taken'}
end
if redis.call('HLEN', holds) >= first then
  local confirmed, lapsed = {}, {}
  local flat = redis.call('HGETALL', holds)
  for i = 1, #flat, 2 do
    local hold = decode_hold(flat[i + 1])
    if hold.confirmed then
      table.insert(confirmed, flat[i])
    elseif hold.lapses_at <= now then
      table.insert(lapsed, flat[i])
    end
  end
  return {'refused', 0, confirmed, lapsed}
end
redis.call('HSET', holds, holder, encode_hold({confirmed = false, lapses_at = lapses_at, requests = {request}}))
redis.call('ZADD', keys.resv_index(), 'NX', 0, hex)
return {'taken'}
