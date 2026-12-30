local now = backend_now()
for index = 1, ARG_COUNT do
  local closure = keys.op_closure(ARGV[index])
  local until_ = redis.call('HGET', closure, 'until')
  if until_ and tonumber(until_) <= now then
    redis.call('DEL', closure)
  end
end
return {'ok'}
