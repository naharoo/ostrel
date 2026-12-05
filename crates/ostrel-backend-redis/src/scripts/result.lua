local call_id = ARGV[1]
local stored = redis.call('HMGET', keys.call(call_id), 'outcome', 'expires_at', 'branches')
if not stored[1] or has_expired(stored[2], backend_now()) then
  return {'absent'}
end
local payload = redis.call('GET', keys.result(call_id))
if not payload then
  return {'absent'}
end
local branches = {}
for _, name in ipairs(decoded(stored[3]) or {}) do
  local fields = redis.call('HMGET', keys.call(call_id), 'dec:' .. name, 'decp:' .. name)
  table.insert(branches, {name, outcome_row(decoded(fields[1])), fields[2] or ''})
end
return {'result', outcome_row(cjson.decode(stored[1])), payload, branches}
