-- How many queued invocations a claim reads from a queue at a time while looking for a claimable one.
local SCAN_WINDOW = 32
-- How long, in microseconds, an invocation that avoids a Session is kept from it.
local AVOIDING = 1000000

-- `call_id, branch, attempt, deadline, record, span id` of a claimed attempt; the record is false if the call is
-- gone. The span id is that of the attempt's dispatch; it is empty only when the call is gone.
local function invocation_row(call_id, branch, attempt)
  local call = redis.call('HMGET', keys.call(call_id), 'deadline', 'init', attempt_field(branch, attempt), 'forwarded_token',
    branch_field(branch, 'state'))
  local span = ''
  if call[3] then
    span = cjson.decode(call[3]).span
  end
  -- The token stays with the call until the whole call ends, but a branch that ended has no use for it.
  local token = call[5] == 'COMPLETED' and '' or call[4] or ''
  return {call_id, branch, attempt, tonumber(call[1]), call[2], span, token}
end

local rows, claimed, next_continuation = {}, {}, ''
-- Whether the claim only follows what it would take, writing nothing, to find the ops whose limited candidates it
-- has no room for.
local dry_run = false
local wanting = {}
-- Whether the claim met an invocation that only its Session is kept from: another registration of its group may take it.
local kept_from_the_session = false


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
-- limit first asks and kept up to date as this claim starts attempts. An op no limit asked about has no count: its
-- attempts are not read, only its lapsed members dropped from the set as an attempt enters it.
local registration = redis.call('HMGET', keys.reg(reg_id), 'session', 'expires_at', 'group', 'ops', 'labels', 'client')
local claimer_group = registration[3]
local running = {}

-- Whether the invocation prefers labels the claimer's registration does not carry and is younger than the wait it
-- keeps such a claimer from it.
local claimer_labels
local function is_deferred(invocation)
  local wanted = invocation[8]
  if not wanted or wanted == '' then
    return false
  end
  if claimer_labels == nil then
    claimer_labels = cjson.decode(registration[5])
  end
  local list = cjson.decode(wanted)
  for i = 1, #list, 2 do
    if claimer_labels[list[i]] ~= list[i + 1] then
      return now < tonumber(invocation[6]) + tonumber(invocation[9])
    end
  end
  return false
end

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
  if limit == nil then
    return true
  end
  local away = 0
  if room then
    away = room[op .. MEMBER_SEPARATOR .. claimer_group]
    if away == nil then
      wanting[op] = true
      return dry_run
    end
  end
  return dry_run or running_of(op) + away < tonumber(limit)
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

-- Where each queue is left by the claim before: `{score, member}` of the last entry it passed over or took, or 'e'
-- for a queue it read to its end. A queue without one is read from its head.
local positions = {}
if continuation ~= '' then
  positions = cjson.decode(continuation).q
end

-- How each queue is read by this claim: once, forward from its position, passing over at most PASS_BOUND entries.
local scans = {}

-- Whether `a` sorts before `b` or is equal, byte by byte as the queue orders members of one score.
local function member_not_after(a, b)
  for i = 1, math.min(#a, #b) do
    local x, y = string.byte(a, i), string.byte(b, i)
    if x ~= y then
      return x < y
    end
  end
  return #a <= #b
end

-- The rank of the first entry after the cursor. An entry that left the queue still places the cursor, by its
-- score and then by its member among the entries of that score.
local function rank_after(queue, cursor)
  local score = redis.call('ZSCORE', queue, cursor[2])
  if score and tonumber(score) == tonumber(cursor[1]) then
    return redis.call('ZRANK', queue, cursor[2]) + 1
  end
  local rank = redis.call('ZCOUNT', queue, '-inf', '(' .. cursor[1])
  for _, member in ipairs(redis.call('ZRANGEBYSCORE', queue, cursor[1], cursor[1])) do
    if not member_not_after(member, cursor[2]) then
      break
    end
    rank = rank + 1
  end
  return rank
end

local function scan_of(queue)
  local scan = scans[queue]
  if not scan then
    scan = {buffer = {}, next = 1, pos = 0, passed = 0, reading = 'open'}
    if positions[queue] == 'e' then
      scan.reading = 'ended'
    elseif positions[queue] then
      scan.pos = rank_after(queue, positions[queue])
    end
    scans[queue] = scan
  end
  return scan
end

-- The next entry of the queue this claim has not read, as `{member, score}`, or nil at its end.
local function next_entry(queue, scan)
  if scan.next > #scan.buffer then
    local window = redis.call('ZRANGE', queue, scan.pos, scan.pos + SCAN_WINDOW - 1, 'WITHSCORES')
    if #window == 0 then
      return nil
    end
    scan.buffer, scan.next = {}, 1
    for i = 1, #window, 2 do
      table.insert(scan.buffer, {window[i], window[i + 1]})
    end
    scan.pos = scan.pos + #scan.buffer
  end
  local entry = scan.buffer[scan.next]
  scan.next = scan.next + 1
  return entry
end

-- Passes over an entry; false, leaving the entry for the next claim, once the bound is reached.
local function pass(scan, entry)
  if scan.passed >= PASS_BOUND then
    scan.reading = 'bound'
    return false
  end
  scan.passed = scan.passed + 1
  scan.last = {entry[2], entry[1]}
  return true
end

-- The oldest claimable invocation of the op's queue of `queue_group`, the group's own or the unassigned `*`, that
-- this claim has not passed or taken. One whose queue expiry has come stays queued for its Queue reaper, one that
-- avoids the Session or that the group may not claim or has no room for stays for the others.
local function claimable_head(op, queue_group)
  local queue = keys.queue(op, queue_group)
  local scan = scan_of(queue)
  local head = scan.head
  if head then
    if has_room(op, head.call_id) then
      return head
    end
    scan.head = nil
    if not pass(scan, {head.inv_id, head.score}) then
      return nil
    end
  end
  if scan.reading ~= 'open' then
    return nil
  end
  while true do
    local entry = next_entry(queue, scan)
    if not entry then
      scan.reading = 'ended'
      return nil
    end
    local invocation = redis.call('HMGET', keys.inv(entry[1]), 'call_id', 'branch', 'attempt', 'expires_at', 'avoid_session',
      'enqueued_at', 'allowed_groups', 'prefer_labels', 'prefer_wait')
    if is_stale(invocation) then
      if not pass(scan, entry) then
        return nil
      end
      drop(queue, entry[1], invocation)
      scan.pos = scan.pos - 1
    elseif tonumber(invocation[4]) > now and not is_avoided(invocation) and is_allowed(invocation[7])
      and not is_deferred(invocation) and has_room(op, invocation[1]) then
      head = {queue = queue, inv_id = entry[1], score = entry[2], enqueued_at = tonumber(entry[2]),
        call_id = invocation[1], branch = invocation[2], attempt = tonumber(invocation[3]), op = op}
      scan.head = head
      return head
    else
      if tonumber(invocation[4]) > now and is_allowed(invocation[7])
        and (is_avoided(invocation) or is_deferred(invocation)) then
        kept_from_the_session = true
      end
      if not pass(scan, entry) then
        return nil
      end
    end
  end
end

local function schedule_timer(kind, timer, id)
  if timer then
    local due = lease_end(now, tonumber(timer))
    if due then
      schedule_expiry(kind, due, id)
    end
  end
end

local function start_attempt(head, group, labels)
  if dry_run then
    table.insert(rows, head.call_id)
    return
  end
  local call = keys.call(head.call_id)
  local id = attempt_id(head.call_id, head.branch, head.attempt)
  if head.inv_id then
    redis.call('ZREM', head.queue, head.inv_id)
    redis.call('DEL', keys.inv(head.inv_id))
    redis.call('ZREM', keys.expiry('Queue'), id)
  end
  local timers = redis.call('HMGET', call, 'attempt_timeout', 'progress_interval', 'stream_idle')
  local attempt = cjson.encode({group = group, reg_id = reg_id, client = registration[6], session = session, node = node_id, labels = labels,
    claimed_at = digits(now), lease_expires_at = digits(lease_expires_at),
    span = redis.call('HGET', call, dispatched_field(head.branch, head.attempt))})
  redis.call('HSET', call, 'state', 'RUNNING', branch_field(head.branch, 'state'), 'RUNNING',
    attempt_field(head.branch, head.attempt), attempt)
  redis.call('HDEL', call, branch_field(head.branch, 'inv'), branch_field(head.branch, 'group'))
  schedule_expiry('AttemptLease', lease_expires_at, id)
  if running[head.op] == nil then
    redis.call('ZREMRANGEBYSCORE', keys.ginflight(head.op, group), '-inf', digits(now))
  else
    running[head.op] = running[head.op] + 1
  end
  enter_group(head.op, group, id, lease_expires_at)
  schedule_timer('AttemptTimeout', timers[1], id)
  schedule_timer('Progress', timers[2], id)
  schedule_timer('StreamIdle', timers[3], head.call_id)
  reconcile_parties(head.call_id)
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
