local now = backend_now()
local nodes = {}
local live = redis.call('ZRANGEBYSCORE', keys.nodes(), '(' .. digits(now), '+inf', 'WITHSCORES')
for i = 1, #live, 2 do
  local node_id = live[i]
  local node = redis.call('HMGET', keys.node(node_id), 'version', 'started_at', 'connections', 'sessions', 'draining')
  if node[1] then
    table.insert(nodes, {node_id, node[1], tonumber(node[2]), tonumber(live[i + 1]), node[3] or '', node[4] or '', node[5] or ''})
  end
end
return nodes
