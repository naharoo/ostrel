local node_id, lease_kind, lease_id = ARGV[1], ARGV[2], ARGV[3]
redis.call('ZREM', keys.nodes(), node_id)
redis.call('DEL', keys.node(node_id))
if redis.call('ZADD', keys.expiry(lease_kind), 'XX', 'LT', 'CH', backend_now(), lease_id) == 1 then
  release_hold(lease_kind, lease_id)
end
return {'ok'}
