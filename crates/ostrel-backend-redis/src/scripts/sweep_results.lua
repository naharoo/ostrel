local batch = tonumber(ARGV[1])
local index = keys.results_expiry()
local due = redis.call('ZRANGEBYSCORE', index, '-inf', digits(backend_now()), 'LIMIT', 0, batch)
for _, call_id in ipairs(due) do
  redis.call('DEL', keys.result(call_id))
  redis.call('ZREM', index, call_id)
end
return {'swept', #due}
