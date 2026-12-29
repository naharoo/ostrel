local hex, holder = ARGV[1], ARGV[2]
local hash, hold = find_hold(hex, holder)
if not hash then
  return {'missing'}
end
hold.confirmed = true
redis.call('HSET', hash, holder, encode_hold(hold))
return {'confirmed'}
