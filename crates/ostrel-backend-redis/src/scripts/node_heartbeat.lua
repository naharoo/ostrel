local node_id, version, started_at, ttl = ARGV[1], ARGV[2], ARGV[3], tonumber(ARGV[4])
local lease_kind, lease_id = ARGV[5], ARGV[6]
-- What the node counts of itself, both empty for a renewal that carries none.
local connections, sessions, draining = ARGV[7], ARGV[8], ARGV[9]
local now = backend_now()
local expires_at = lease_end(now, ttl)
if not expires_at then
  return {'beyond_time_range', now}
end
local node = keys.node(node_id)
redis.call('HSET', node, 'version', version, 'started_at', started_at)
if connections ~= '' then
  redis.call('HSET', node, 'connections', connections, 'sessions', sessions, 'draining', draining)
else
  redis.call('HDEL', node, 'connections', 'sessions', 'draining')
end
set_native_expiry(node, expires_at)
redis.call('ZADD', keys.nodes(), expires_at, node_id)
schedule_expiry(lease_kind, expires_at, lease_id)
return {'ok'}
