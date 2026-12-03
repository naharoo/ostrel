local now = backend_now()
local nodes = {}
for _, node_id in ipairs(redis.call('ZRANGEBYSCORE', keys.nodes(), '(' .. digits(now), '+inf')) do
  local node = redis.call('HMGET', keys.node(node_id), 'version', 'started_at')
  if node[1] then
    table.insert(nodes, {node_id, node[1], tonumber(node[2])})
  end
end
return nodes
