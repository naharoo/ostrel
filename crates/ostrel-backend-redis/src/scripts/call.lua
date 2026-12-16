local call = keys.call(ARGV[1])
local stored = redis.call('HMGET', call, 'init', 'admitted_at', 'deadline', 'state', 'cancel', 'progress',
  'expires_at', 'dedup', 'wait_until', 'span', 'progress_at', 'forwarded_token')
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
    tonumber(attempt.lease_expires_at), stopping, outcome_row(attempt.outcome), ended_at, attempt.client, attempt.span, attempt.redelivered and 1 or 0}
end

-- The row of the branch `name`: its state, current attempt, retries, redeliveries, outcome, attempts, pending outcome
-- the group whose queue holds its invocation, which is none for the unassigned queue, the groups the invocation was moved
-- out of, and the span id of each attempt dispatched.
local function branch_row(name)
  local branch = redis.call('HMGET', call, branch_field(name, 'state'), branch_field(name, 'current_attempt'),
    branch_field(name, 'retries'), branch_field(name, 'redeliveries'), branch_field(name, 'outcome'),
    branch_field(name, 'pending'), branch_field(name, 'group'), branch_field(name, 'passed'))
  local current_attempt = tonumber(branch[2])
  local attempts = {}
  for number = 1, current_attempt do
    local json = redis.call('HGET', call, attempt_field(name, number))
    if json then
      table.insert(attempts, attempt_row(number, cjson.decode(json)))
    end
  end
  local dispatched = {}
  for number = 1, current_attempt do
    local span = redis.call('HGET', call, dispatched_field(name, number))
    if span then
      local queued = tonumber(redis.call('HGET', call, queued_field(name, number))) or tonumber(stored[2])
      local unclaimed = decoded(redis.call('HGET', call, unclaimed_end_field(name, number)))
      table.insert(dispatched, {number, span, queued,
        optional(unclaimed, function(end_of) return {tonumber(end_of.at), outcome_row(end_of.outcome), end_of.group or ''} end)})
    end
  end
  local scheduled = {}
  for _, retry in ipairs(decoded(redis.call('HGET', call, branch_field(name, 'retry_log'))) or {}) do
    table.insert(scheduled, {retry.attempt, tonumber(retry.scheduled_at), tonumber(retry.due_at)})
  end
  local passed = {}
  for _, group in ipairs(decoded(branch[8]) or {}) do
    table.insert(passed, {group})
  end
  return {name, branch[1], current_attempt, tonumber(branch[3]), tonumber(branch[4]),
    outcome_row(decoded(branch[5])), attempts, outcome_row(decoded(branch[6])),
    optional(branch[7] ~= '*' and branch[7], function(group) return {group} end), passed, dispatched, scheduled}
end
local extra = redis.call('HMGET', call, 'outcome', 'branches', 'collect', 'decided', 'dispatch')
local names = decoded(extra[2])
local branch_rows = {}
if names then
  for _, name in ipairs(names) do
    table.insert(branch_rows, branch_row(name))
  end
else
  table.insert(branch_rows, branch_row(UNICAST))
end
local outcome = outcome_row(decoded(extra[1]))
local rule = optional(decoded(extra[3]), function(collect) return {collect.kind, tonumber(collect.n or 0)} end)
local decided = optional(decoded(extra[4]), function(decided)
  local results = {}
  for _, name in ipairs(names) do
    local fields = redis.call('HMGET', call, 'dec:' .. name, 'decp:' .. name)
    table.insert(results, {name, outcome_row(decoded(fields[1])), fields[2] or ''})
  end
  return {outcome_row(decided.outcome), results}
end)
local cancel = optional(decoded(stored[5]), function(mark) return {tonumber(mark.requested_at), mark.reason, mark.by} end)
-- The report as sent, then the Backend time it was recorded at.
local progress = optional(stored[6], function(report)
  return {report, tonumber(stored[11])}
end)
local expires_at = optional(stored[7], function(at) return {tonumber(at)} end)
local wait_until = optional(stored[9], function(at) return {tonumber(at)} end)
local dedup = optional(stored[8], function(name)
  local scope_hash, key_hash = string.match(name, ':(%x+):(%x+)$')
  return {scope_hash, key_hash}
end)
return {'call', stored[1], tonumber(stored[2]), tonumber(stored[3]), stored[4], outcome, branch_rows, cancel, progress,
  dedup, expires_at, wait_until, rule, decided, stored[10], stored[12] or ''}
