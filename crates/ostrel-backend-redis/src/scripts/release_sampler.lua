local lease = keys.sampler()
if redis.call('HGET', lease, 'node') == ARGV[1] then
  redis.call('DEL', lease)
end
return {'ok'}
