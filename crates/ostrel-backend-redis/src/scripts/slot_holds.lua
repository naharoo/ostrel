local cursor, batch = ARGV[1], tonumber(ARGV[2])
local now = backend_now()
local from = '-'
local needed = batch
if cursor ~= '' then
  from = '[' .. cursor
  needed = needed + redis.call('HLEN', keys.resv_slots(cursor))
end
local rows, count = {}, 0
for _, hex in ipairs(redis.call('ZRANGEBYLEX', keys.resv_index(), from, '+')) do
  local flat = redis.call('HGETALL', keys.resv_slots(hex))
  for i = 1, #flat, 2 do
    local hold = decode_hold(flat[i + 1])
    local state = 'reserved'
    if hold.confirmed then
      state = 'confirmed'
    elseif hold.lapses_at <= now then
      state = 'lapsed'
    end
    table.insert(rows, {hex, flat[i], state})
    count = count + 1
  end
  if count >= needed then
    break
  end
end
return rows
