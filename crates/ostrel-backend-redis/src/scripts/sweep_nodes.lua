local batch = tonumber(ARGV[1])
local due = redis.call('ZRANGEBYSCORE', keys.nodes(), '-inf', digits(backend_now()), 'LIMIT', 0, batch)
for _, node_id in ipairs(due) do
  redis.call('ZREM', keys.nodes(), node_id)
  redis.call('DEL', keys.node(node_id))
end
return {'swept', #due}
