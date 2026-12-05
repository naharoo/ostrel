local call = keys.call(ARGV[1])
local stored = redis.call('HMGET', call, 'init', 'admitted_at', 'deadline', 'state', 'cancel', 'progress',
  'expires_at', 'dedup', 'wait_until')
if not stored[1] or has_expired(stored[7], backend_now()) then
  return {'absent'}
end

-- Nothing for no value, else the value's fields.
local function optional(value, fields)
  if not value then
    return {}
  end
  return fields(value)
end

local function attempt_row(number, attempt)
  local labels = {}
  for name, value in pairs(attempt.labels) do
    table.insert(labels, name)
    table.insert(labels, value)
  end
  local stopping = optional(attempt.stopping, function(mark) return {mark.reason, tonumber(mark.since)} end)
  local ended_at = optional(attempt.ended_at, function(at) return {tonumber(at)} end)
  return {number, attempt.group, attempt.reg_id, attempt.session, attempt.node, labels, tonumber(attempt.claimed_at),
    tonumber(attempt.lease_expires_at), stopping, outcome_row(attempt.outcome), ended_at}
end

local branch = redis.call('HMGET', call, branch_field(UNICAST, 'state'), branch_field(UNICAST, 'current_attempt'),
  branch_field(UNICAST, 'retries'), branch_field(UNICAST, 'redeliveries'), branch_field(UNICAST, 'outcome'),
  branch_field(UNICAST, 'pending'))
local current_attempt = tonumber(branch[2])
local attempts = {}
for number = 1, current_attempt do
  local json = redis.call('HGET', call, attempt_field(UNICAST, number))
  if json then
    table.insert(attempts, attempt_row(number, cjson.decode(json)))
  end
end
local outcome = outcome_row(decoded(branch[5]))
local branch_row = {UNICAST, branch[1], current_attempt, tonumber(branch[3]), tonumber(branch[4]), outcome, attempts,
  outcome_row(decoded(branch[6]))}
local cancel = optional(decoded(stored[5]), function(mark) return {tonumber(mark.requested_at), mark.reason, mark.by} end)
local progress = optional(stored[6], function(report) return {report} end)
local expires_at = optional(stored[7], function(at) return {tonumber(at)} end)
local wait_until = optional(stored[9], function(at) return {tonumber(at)} end)
local dedup = optional(stored[8], function(name)
  local scope_hash, key_hash = string.match(name, ':(%x+):(%x+)$')
  return {scope_hash, key_hash}
end)
return {'call', stored[1], tonumber(stored[2]), tonumber(stored[3]), stored[4], outcome, {branch_row}, cancel, progress,
  dedup, expires_at, wait_until}
