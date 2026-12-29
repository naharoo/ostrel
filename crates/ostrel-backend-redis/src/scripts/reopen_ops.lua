local owner = ARGV[1]
for index = 2, ARG_COUNT do
  local closure = keys.op_closure(ARGV[index])
  if redis.call('HGET', closure, 'owner') == owner then
    redis.call('DEL', closure)
  end
end
return {'ok'}
