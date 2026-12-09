-- Each heartbeat entry is sent as this many arguments, after the count of entries.
local ENTRY_ARGS = 9
local count = tonumber(ARGV[1])
local now = backend_now()

local entries = {}
for i = 1, count do
  local base = 1 + (i - 1) * ENTRY_ARGS
  local lease_expires_at = lease_end(now, tonumber(ARGV[base + 6]))
  if not lease_expires_at then
    return {'beyond_time_range', i, now}
  end
  entries[i] = {call_id = ARGV[base + 1], branch = ARGV[base + 2], number = tonumber(ARGV[base + 3]),
    session = ARGV[base + 4], node = ARGV[base + 5], lease_expires_at = lease_expires_at,
    reported = ARGV[base + 7] == '1', report = ARGV[base + 8], report_id = ARGV[base + 9]}
end

-- A Session holds an attempt while it is the attempt's Session or holds the live registration the attempt was
-- claimed through, and that registration belongs to the client the attempt was claimed for; to any other Session
-- the attempt is gone, and nothing changes. An attempt that records no client is held by its own Session only:
-- a stored registration's client is never empty, so no registration's client equals none.
local function holds(record, session)
  if record.session == session then
    return true
  end
  local registration = redis.call('HMGET', keys.reg(record.reg_id), 'session', 'expires_at', 'client')
  return registration[1] == session and tonumber(registration[2]) > now and registration[3] == record.client
end

-- Renews a live attempt whose lease has not ended and moves it to the entry's Session and node. Only a progress
-- report re-arms the attempt's Progress entry, and only while the attempt is not stopping.
local reported_calls, reported_order = {}, {}

local function renew(entry)
  local call = load_call(entry.call_id, now, entry.branch)
  if not call or call.outcome then
    return {'gone'}
  end
  local attempt = live_attempt(claimed_attempts(call), entry.branch, entry.number)
  if not attempt or tonumber(attempt.record.lease_expires_at) <= now or not holds(attempt.record, entry.session) then
    return {'gone'}
  end
  local record = attempt.record
  local id = attempt_id(call.id, call.branch, attempt.number)
  record.session = entry.session
  record.node = entry.node
  record.lease_expires_at = digits(entry.lease_expires_at)
  redis.call('ZADD', keys.expiry('AttemptLease'), entry.lease_expires_at, id)
  enter_group(call.op, record.group, id, entry.lease_expires_at)
  -- An entry whose report id and attempt are those its branch recorded last is that report sent again: it keeps the
  -- first stamp and re-arms and announces nothing.
  local id_field = branch_field(entry.branch, 'progress_id')
  local report_key = entry.number .. ':' .. entry.report_id
  if entry.reported and redis.call('HGET', call.key, id_field) ~= report_key then
    record.progress_from = digits(now)
    redis.call('HSET', call.key, 'progress', entry.report, 'progress_at', digits(now), id_field, report_key)
    local due = call.progress_interval and lease_end(now, call.progress_interval)
    if due and not record.stopping then
      redis.call('ZADD', keys.expiry('Progress'), due, id)
    end
    if not reported_calls[call.id] then
      reported_calls[call.id] = true
      table.insert(reported_order, call.id)
    end
  end
  save_attempt(call, attempt)
  if record.stopping then
    return {'cancel_requested', record.stopping.reason}
  end
  return {'running'}
end

local states = {}
for i = 1, count do
  states[i] = renew(entries[i])
end
-- One call is announced once per heartbeat, however many of its branches reported in it.
for _, call_id in ipairs(reported_order) do
  publish_call_changed(call_id, 'RUNNING')
end
return {'renewed', states}
