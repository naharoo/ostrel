local hex, holder = ARGV[1], ARGV[2]
local hash, hold = find_hold(hex, holder)
if not hash then
  return {0}
end
remove_hold(hash, hex, holder)
if hold.after then
  restore_arrival(hex, hold.after, hold.before)
end
return {1}
