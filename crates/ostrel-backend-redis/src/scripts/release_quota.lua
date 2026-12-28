local hex, holder, request = ARGV[1], ARGV[2], ARGV[3]
local hash, hold = find_hold(hex, holder)
if not hash or hold.confirmed then
  return {0}
end
local remaining = {}
for _, held in ipairs(hold.requests) do
  if held ~= request then
    table.insert(remaining, held)
  end
end
if #remaining > 0 then
  hold.requests = remaining
  redis.call('HSET', hash, holder, encode_hold(hold))
  return {0}
end
remove_hold(hash, hex, holder)
if hold.after then
  restore_arrival(hex, hold.after, hold.before)
end
return {1}
