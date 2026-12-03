local index = keys.expiry(ARGV[1])
for i = 1, tonumber(ARGV[2]) do
  redis.call('ZREM', index, ARGV[2 + i])
end
return {'acked'}
