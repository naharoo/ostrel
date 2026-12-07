local call_id = ARGV[1]
local call = keys.call(call_id)
local stored = redis.call('HMGET', call, 'op', 'expires_at', 'branches', 'state', 'decided')
if not stored[1] or has_expired(stored[2], backend_now()) then
  return {'absent'}
end
if stored[4] == 'COMPLETED' and not redis.call('GET', keys.result(call_id)) then
  return {'absent'}
end
local rows = {}
for _, name in ipairs(decoded(stored[3]) or {}) do
  if stored[5] then
    local fields = redis.call('HMGET', call, 'dec:' .. name, 'decp:' .. name)
    table.insert(rows, {name, outcome_row(decoded(fields[1])), fields[2] or ''})
  else
    local fields = redis.call('HMGET', call, branch_field(name, 'state'), branch_field(name, 'outcome'),
      branch_field(name, 'payload'))
    if fields[1] == 'COMPLETED' then
      table.insert(rows, {name, outcome_row(decoded(fields[2])), fields[3] or ''})
    end
  end
end
return {'branches', rows}
