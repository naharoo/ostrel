local package = ARGV[1]
local contract = keys.contract(package)
if not redis.call('HGET', contract, 'latest') or redis.call('HGET', contract, 'deleted') == '1' then
  return {'gone'}
end
for index = 2, ARG_COUNT do
  redis.call('DEL', keys.op_closure(ARGV[index]))
end
return {'stands'}
