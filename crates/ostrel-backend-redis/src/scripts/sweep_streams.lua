local batch = tonumber(ARGV[1])
local due = redis.call('ZRANGEBYSCORE', keys.streams_expiry(), '-inf', digits(backend_now()), 'LIMIT', 0, batch)
local swept = 0
for _, call_id in ipairs(due) do
  for _, direction in ipairs({'up', 'down'}) do
    local existed = redis.call('DEL', keys.stream(call_id, direction))
    local fields = redis.call('HDEL', keys.call(call_id), stream_field(direction, 'gseq'),
      stream_field(direction, 'gbytes'), stream_field(direction, 'last'), stream_field(direction, 'bytes'),
      stream_field(direction, 'closed'), stream_field(direction, 'tail'))
    if existed > 0 or fields > 0 then
      swept = swept + 1
    end
  end
  redis.call('ZREM', keys.streams_expiry(), call_id)
end
return {'swept', swept}
