local batch = tonumber(ARGV[1])
local due = redis.call('ZRANGEBYSCORE', keys.calls_expiry(), '-inf', digits(backend_now()), 'LIMIT', 0, batch)
for _, call_id in ipairs(due) do
  purge_call(call_id)
end
return {'swept', #due}
