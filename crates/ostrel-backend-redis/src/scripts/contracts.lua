local current = tonumber(redis.call('GET', keys.contracts_seq()) or '0')
local since = tonumber(ARGV[1])
-- A caller ahead of the sequence saw changes this Backend lost, so it gets every contract.
if since > current then
  since = 0
end
local changes = {}
for _, package in ipairs(redis.call('ZRANGEBYSCORE', keys.contracts_log(), '(' .. digits(since), '+inf')) do
  local contract = keys.contract(package)
  if redis.call('HGET', contract, 'deleted') == '1' then
    table.insert(changes, {package, 'deleted'})
  else
    local latest = tonumber(redis.call('HGET', contract, 'latest'))
    table.insert(changes, {package, 'latest', revision_with_descriptor_set(package, latest)})
  end
end
return {current, changes}
