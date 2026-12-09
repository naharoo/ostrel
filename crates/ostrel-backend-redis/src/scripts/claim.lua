local claim_id, reg_id, session, node_id = ARGV[1], ARGV[2], ARGV[3], ARGV[4]
local max, lease_ttl, replay_window = tonumber(ARGV[5]), tonumber(ARGV[6]), tonumber(ARGV[7])
-- The ids of the attempt spans the claim may create, one for each of its `max` invocations, from ARGV[8] on.
-- How many queued invocations a claim reads from a queue at a time while looking for a claimable one.
local SCAN_WINDOW = 32
-- How long, in microseconds, an invocation that avoids a Session is kept from it.
local AVOIDING = 1000000

local now = backend_now()
local lease_expires_at = lease_end(now, lease_ttl)
if not lease_expires_at then
  return {'beyond_time_range', now}
end

-- `call_id, branch, attempt, deadline, record, span id` of a claimed attempt; the record is false if the call is
-- gone, and the span id is empty for an attempt stored without one.
local function invocation_row(call_id, branch, attempt)
  local call = redis.call('HMGET', keys.call(call_id), 'deadline', 'init', attempt_field(branch, attempt))
  local span = ''
  if call[3] then
    span = cjson.decode(call[3]).span or ''
  end
  return {call_id, branch, attempt, tonumber(call[1]), call[2], span}
end

local claim_key = keys.claim(claim_id)
local request = cjson.encode({reg_id, session, node_id, ARGV[5], ARGV[6]})
local earlier = redis.call('GET', claim_key)
if earlier then
  local claim = cjson.decode(earlier)
  if now - tonumber(claim.claimed_at) < replay_window then
    if claim.request ~= request then
      return {'reused'}
    end
    local rows = {}
    for _, attempt in ipairs(claim.attempts) do
      table.insert(rows, invocation_row(attempt[1], attempt[2], tonumber(attempt[3])))
    end
    return {'claimed', tonumber(claim.lease_expires_at), rows}
  end
end

local rows, claimed = {}, {}

-- An invocation is stale once its branch is no longer queued at its attempt; it is deleted where it is found.
local function is_stale(invocation)
  if not invocation[1] then
    return true
  end
  local branch = invocation[2]
  local call = redis.call('HMGET', keys.call(invocation[1]), branch_field(branch, 'state'),
    branch_field(branch, 'current_attempt'))
  return call[1] ~= 'QUEUED' or tonumber(call[2]) ~= tonumber(invocation[3])
end

local function drop(queue, inv_id, invocation)
  redis.call('ZREM', queue, inv_id)
  redis.call('DEL', keys.inv(inv_id))
  if invocation[1] then
    redis.call('ZREM', keys.expiry('Queue'), attempt_id(invocation[1], invocation[2], tonumber(invocation[3])))
  end
end

-- Whether the invocation avoids the claiming Session and is younger than the second it is kept from it.
local function is_avoided(invocation)
  return invocation[5] == session and now < tonumber(invocation[6]) + AVOIDING
end

-- The registration this claim is for, and how many attempts of each op already run in its group, counted when a
-- limit first asks and kept up to date as this claim starts attempts.
local registration = redis.call('HMGET', keys.reg(reg_id), 'session', 'expires_at', 'group', 'ops', 'labels', 'client')
local claimer_group = registration[3]
local running = {}

-- The attempts of `op` that run in the claimer's group.
local function running_of(op)
  if running[op] == nil then
    running[op] = running_in_group(op, claimer_group, now)
  end
  return running[op]
end

-- Whether the call's policy leaves the claimer's group room for one more attempt of `op`: the group's own limit,
-- else the default one, and none at all if the call names neither.
local function has_room(op, call_id)
  local json = redis.call('HGET', keys.call(call_id), 'group_limits')
  if not json then
    return true
  end
  local limits = cjson.decode(json)
  local limit = limits.d
  if limits.g and limits.g[claimer_group] then
    limit = limits.g[claimer_group]
  end
  return limit == nil or running_of(op) < tonumber(limit)
end

-- Whether the invocation may be claimed by the claimer's group: any group may claim it unless it names the groups
-- that may.
local function is_allowed(allowed_groups)
  if not allowed_groups or allowed_groups == '' then
    return true
  end
  for _, allowed in ipairs(cjson.decode(allowed_groups)) do
    if allowed == claimer_group then
      return true
    end
  end
  return false
end

-- The oldest claimable invocation of the op's queue of `queue_group`, the group's own or the unassigned `*`. One
-- whose queue expiry has come stays queued for its Queue reaper, one that avoids the Session or that the group may
-- not claim or has no room for stays for the others.
local function claimable_head(op, queue_group)
  local queue = keys.queue(op, queue_group)
  local start = 0
  while true do
    local window = redis.call('ZRANGE', queue, start, start + SCAN_WINDOW - 1, 'WITHSCORES')
    if #window == 0 then
      return nil
    end
    local dropped = 0
    for i = 1, #window, 2 do
      local inv_id = window[i]
      local invocation = redis.call('HMGET', keys.inv(inv_id), 'call_id', 'branch', 'attempt', 'expires_at', 'avoid_session',
        'enqueued_at', 'allowed_groups')
      if is_stale(invocation) then
        drop(queue, inv_id, invocation)
        dropped = dropped + 1
      elseif tonumber(invocation[4]) > now and not is_avoided(invocation) and is_allowed(invocation[7])
        and has_room(op, invocation[1]) then
        return {queue = queue, inv_id = inv_id, enqueued_at = tonumber(window[i + 1]),
          call_id = invocation[1], branch = invocation[2], attempt = tonumber(invocation[3]), op = op}
      end
    end
    start = start + #window / 2 - dropped
  end
end

local function schedule_timer(kind, timer, id)
  if timer then
    local due = lease_end(now, tonumber(timer))
    if due then
      redis.call('ZADD', keys.expiry(kind), due, id)
    end
  end
end

local function start_attempt(head, group, labels)
  local call = keys.call(head.call_id)
  local id = attempt_id(head.call_id, head.branch, head.attempt)
  redis.call('ZREM', head.queue, head.inv_id)
  redis.call('DEL', keys.inv(head.inv_id))
  redis.call('ZREM', keys.expiry('Queue'), id)
  local timers = redis.call('HMGET', call, 'attempt_timeout', 'progress_interval')
  local attempt = cjson.encode({group = group, reg_id = reg_id, client = registration[6] or '', session = session, node = node_id, labels = labels,
    claimed_at = digits(now), lease_expires_at = digits(lease_expires_at), span = ARGV[7 + #rows + 1]})
  redis.call('HSET', call, 'state', 'RUNNING', branch_field(head.branch, 'state'), 'RUNNING',
    attempt_field(head.branch, head.attempt), attempt)
  redis.call('HDEL', call, branch_field(head.branch, 'inv'), branch_field(head.branch, 'group'))
  redis.call('ZADD', keys.expiry('AttemptLease'), lease_expires_at, id)
  local before = running_of(head.op)
  enter_group(head.op, group, id, lease_expires_at)
  running[head.op] = before + 1
  schedule_timer('AttemptTimeout', timers[1], id)
  schedule_timer('Progress', timers[2], id)
  publish_call_changed(head.call_id, 'RUNNING')
  table.insert(rows, invocation_row(head.call_id, head.branch, head.attempt))
  table.insert(claimed, {head.call_id, head.branch, digits(head.attempt)})
end

local function oldest_first(a, b)
  if a.enqueued_at ~= b.enqueued_at then
    return a.enqueued_at < b.enqueued_at
  end
  return a.inv_id < b.inv_id
end

-- Rounds: each takes the oldest claimable invocation of every op of the registration, oldest first, so a busy
-- op cannot starve another.
if registration[1] == session and tonumber(registration[2]) > now then
  local group, ops, labels = registration[3], cjson.decode(registration[4]), cjson.decode(registration[5])
  while #rows < max do
    local heads = {}
    for _, op in ipairs(ops) do
      local own, unassigned = claimable_head(op, group), claimable_head(op, '*')
      local head = own
      if own and unassigned then
        if oldest_first(unassigned, own) then
          head = unassigned
        end
      else
        head = own or unassigned
      end
      if head then
        table.insert(heads, head)
      end
    end
    if #heads == 0 then
      break
    end
    table.sort(heads, oldest_first)
    for _, head in ipairs(heads) do
      if #rows >= max then
        break
      end
      start_attempt(head, group, labels)
    end
  end
end

redis.call('SET', claim_key, cjson.encode({request = request, claimed_at = digits(now),
  lease_expires_at = digits(lease_expires_at), attempts = claimed}))
set_native_expiry(claim_key, now + replay_window)
return {'claimed', lease_expires_at, rows}
