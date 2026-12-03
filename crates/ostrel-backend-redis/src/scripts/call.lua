local call = keys.call(ARGV[1])
local stored = redis.call('HMGET', call, 'init', 'admitted_at', 'deadline', 'state', 'outcome')
if not stored[1] then
  return {'absent'}
end

-- Nothing for no outcome, else `code, executed, attempts`.
local function outcome_row(json)
  if not json then
    return {}
  end
  local outcome = cjson.decode(json)
  return {outcome.code, outcome.executed, tonumber(outcome.attempts)}
end

local function attempt_row(attempt, json)
  local stored_attempt = cjson.decode(json)
  local labels = {}
  for name, value in pairs(stored_attempt.labels) do
    table.insert(labels, name)
    table.insert(labels, value)
  end
  return {attempt, stored_attempt.group, stored_attempt.reg_id, stored_attempt.session, stored_attempt.node,
    labels, tonumber(stored_attempt.claimed_at), tonumber(stored_attempt.lease_expires_at)}
end

local unicast = ''
local branch = redis.call('HMGET', call, branch_field(unicast, 'state'), branch_field(unicast, 'current_attempt'),
  branch_field(unicast, 'retries'), branch_field(unicast, 'redeliveries'), branch_field(unicast, 'outcome'))
local current_attempt = tonumber(branch[2])
local attempts = {}
for attempt = 1, current_attempt do
  local json = redis.call('HGET', call, attempt_field(unicast, attempt))
  if json then
    table.insert(attempts, attempt_row(attempt, json))
  end
end
local branch_row = {unicast, branch[1], current_attempt, tonumber(branch[3]), tonumber(branch[4]),
  outcome_row(branch[5]), attempts}
return {'call', stored[1], tonumber(stored[2]), tonumber(stored[3]), stored[4], outcome_row(stored[5]), {branch_row}}
