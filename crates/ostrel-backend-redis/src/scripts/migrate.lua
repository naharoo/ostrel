local previous = redis.call('GET', KEYS[1])
if not previous or previous == ARGV[2] then
  redis.call('SET', KEYS[1], ARGV[1])
end
return previous
