local package, expect_seq, channel = ARGV[1], ARGV[2], ARGV[3]
local contract = keys.contract(package)
local latest = tonumber(redis.call('HGET', contract, 'latest'))
if not latest then
  return {'unknown'}
end
if redis.call('HGET', contract, 'deleted') == '1' then
  return {'unchanged', latest}
end
local refused = refuse_seq(expect_seq)
if refused then
  return refused
end
for _, revision in ipairs(stored_revisions(contract)) do
  local field = 'rev:' .. digits(revision)
  redis.call('HDEL', contract, field .. ':hash', field .. ':meta')
  redis.call('DEL', keys.contract_blob(package, revision))
end
redis.call('HSET', contract, 'deleted', '1')
local seq = record_contract_change(package, channel)
return {'written', seq, latest}
