local call = keys.call(ARGV[1])
local stored = redis.call('HMGET', call, 'init', 'admitted_at', 'deadline', 'state', 'cancel', 'progress',
  'expires_at', 'dedup', 'wait_until', 'span', 'progress_at')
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
    tonumber(attempt.lease_expires_at), stopping, outcome_row(attempt.outcome), ended_at, attempt.client or '', attempt.span or ''}
end

-- The row of the branch `name`: its state, current attempt, retries, redeliveries, outcome, attempts, pending outcome
-- the group whose queue holds its invocation, which is none for the unassigned queue, and the span id of each attempt
-- dispatched.
local function branch_row(name)
  local branch = redis.call('HMGET', call, branch_field(name, 'state'), branch_field(name, 'current_attempt'),
    branch_field(name, 'retries'), branch_field(name, 'redeliveries'), branch_field(name, 'outcome'),
    branch_field(name, 'pending'), branch_field(name, 'group'))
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
      table.insert(dispatched, {number, span})
    end
  end
  return {name, branch[1], current_attempt, tonumber(branch[3]), tonumber(branch[4]),
    outcome_row(decoded(branch[5])), attempts, outcome_row(decoded(branch[6])),
    optional(branch[7] ~= '*' and branch[7], function(group) return {group} end), dispatched}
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
-- The report as sent, then the Backend time it was recorded at. The stamp holds the digest of the report it stamps, so
-- a report written without it (before reports were stamped, or by a node that does not know the stamp) has no time.
local progress = optional(stored[6], function(report)
  local digest, micros = string.match(stored[11] or '', '^(%x+):(%d+)$')
  if digest == redis.sha1hex(report) then
    return {report, tonumber(micros)}
  end
  return {report}
end)
local expires_at = optional(stored[7], function(at) return {tonumber(at)} end)
local wait_until = optional(stored[9], function(at) return {tonumber(at)} end)
local dedup = optional(stored[8], function(name)
  local scope_hash, key_hash = string.match(name, ':(%x+):(%x+)$')
  return {scope_hash, key_hash}
end)
return {'call', stored[1], tonumber(stored[2]), tonumber(stored[3]), stored[4], outcome, branch_rows, cancel, progress,
  dedup, expires_at, wait_until, rule, decided, stored[10] or ''}
