local batch, retained, age = tonumber(ARGV[1]), tonumber(ARGV[2]), tonumber(ARGV[3])
local cutoff = backend_now() - age
local deleted = 0
for _, package in ipairs(redis.call('ZRANGE', keys.contracts_log(), 0, -1)) do
  if deleted >= batch then
    break
  end
  local contract = keys.contract(package)
  local revisions = stored_revisions(contract)
  for i = 1, #revisions - retained do
    if deleted >= batch then
      break
    end
    local replaced_at = revision_meta(contract, revisions[i + 1])[4]
    if replaced_at > cutoff then
      break
    end
    local field = 'rev:' .. digits(revisions[i])
    redis.call('HDEL', contract, field .. ':hash', field .. ':meta')
    redis.call('DEL', keys.contract_blob(package, revisions[i]))
    deleted = deleted + 1
  end
end
return {'swept', deleted}
