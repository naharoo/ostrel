local op, group, holder = ARGV[1], ARGV[2], ARGV[3]
local lock = keys.group_lock(op, group)
if redis.call('HGET', lock, 'holder') == holder then
  redis.call('DEL', lock)
end
return {'ok'}
