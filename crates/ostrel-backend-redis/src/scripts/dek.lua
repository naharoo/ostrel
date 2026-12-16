local held = redis.call('HMGET', keys.dek(ARGV[1]), 'payload', 'expires_at')
if not held[1] or tonumber(held[2]) <= backend_now() then
  return {'absent'}
end
return {'dek', held[1]}
