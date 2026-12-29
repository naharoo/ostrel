local MEMBER_SEPARATOR = '\31'
local SUBJECT_SEPARATOR = '|'

-- An integral Lua number as decimal digits; `..` and tostring would print large numbers in exponent form.
local function digits(number)
  return string.format('%.0f', number)
end

local function key(name)
  return P .. name
end

-- The fields of a stream entry, as `XRANGE` replies them in a flat list, by name.
local function stream_fields(flat)
  local fields = {}
  for i = 1, #flat, 2 do
    fields[flat[i]] = flat[i + 1]
  end
  return fields
end

local keys = {
  contracts_seq = function() return key('contracts:seq') end,
  contracts_log = function() return key('contracts:log') end,
  contract = function(package) return key('contract:' .. package) end,
  contract_blob = function(package, revision)
    return key('contract:' .. package .. ':blob:' .. digits(revision))
  end,
  audit = function() return key('audit') end,
  dek = function(dek_id) return key('dek:' .. dek_id) end,
  nodes = function() return key('nodes') end,
  node = function(node_id) return key('node:' .. node_id) end,
  sampler = function() return key('sampler') end,
  calls_by_op = function() return key('calls:by_op') end,
  reconcile_in_flight = function() return key('reconcile:in_flight') end,
  index_queues = function() return key('index:queues') end,
  index_member_ops = function() return key('index:member_ops') end,
  reg = function(reg_id) return key('reg:' .. reg_id) end,
  regs = function() return key('regs') end,
  members = function(op) return key('members:' .. op) end,
  member_info = function(op) return key('member_info:' .. op) end,
  expiry = function(kind) return key('exp:' .. kind) end,
  expiry_held = function(kind) return key('exp:held:' .. kind) end,
  expiry_holders = function(kind) return key('exp:holders:' .. kind) end,
  expiry_claims = function(kind) return key('exp:claims:' .. kind) end,
  expiry_claim = function(kind, claim_id) return key('exp:claim:' .. kind .. ':' .. claim_id) end,
  expiry_claim_ids = function(kind, claim_id) return key('exp:claimed:' .. kind .. ':' .. claim_id) end,
  call = function(call_id) return key('call:' .. call_id) end,
  result = function(call_id) return key('call:' .. call_id .. ':result') end,
  calls = function() return key('calls') end,
  calls_active = function() return key('calls:active') end,
  calls_waiting = function(op) return key('calls:waiting:' .. op) end,
  calls_done = function() return key('calls:done') end,
  calls_expiry = function() return key('calls:expiry') end,
  calls_node = function(node_id) return key('calls:node:' .. node_id) end,
  streams_expiry = function() return key('streams:expiry') end,
  stream = function(call_id, direction) return key('call:' .. call_id .. ':s:' .. direction) end,
  results_expiry = function() return key('results:expiry') end,
  regs_expiry = function() return key('regs:expiry') end,
  regs_membership = function() return key('regs:membership') end,
  invs_seq = function() return key('invs:seq') end,
  inv = function(inv_id) return key('inv:' .. inv_id) end,
  queue = function(op, group) return key('q:' .. op .. ':' .. group) end,
  claim = function(claim_id) return key('claim:' .. claim_id) end,
  dedup = function(name) return key('dedup:' .. name) end,
  dedup_expiry = function() return key('dedup:expiry') end,
  dedup_inflight = function() return key('dedup:inflight') end,
  answer = function(call_id) return key('admit:' .. call_id) end,
  quota_rate = function(name) return key('quota:rate:' .. name) end,
  quota_rate_expiry = function() return key('quota:rate:expiry') end,
  quota_slots = function(name) return key('quota:slots:' .. name) end,
  quota_slots_index = function() return key('quota:slots:index') end,
  ginflight = function(op, group) return key('ginflight:' .. op .. ':' .. group) end,
  resv_slots = function(hex) return key('resv:slots:' .. hex) end,
  resv_rates = function(hex) return key('resv:rates:' .. hex) end,
  resv_index = function() return key('resv:index') end,
  fence = function(call_id) return key('fence:' .. call_id) end,
  credited = function(reg_id) return key('credited:' .. reg_id) end,
  group_lock = function(op, group) return key('glock:' .. op .. ':' .. group) end,
  claim_anchor = function(claim) return key('anchor:' .. claim) end,
  op_closure = function(op) return key('closure:' .. op) end,
}

-- The notification channels of the calls and queues a script finds in the state it reads.
local channels = {
  call = function(call_id) return key('call:' .. call_id) end,
  queue = function(op, group) return key('queue:' .. op .. ':' .. group) end,
  node = function(node_id) return key('node:' .. node_id) end,
}

-- The expiry id of an attempt: `call_id|branch|attempt`, with an empty branch for a unicast call.
local function attempt_id(call_id, branch, attempt)
  return call_id .. SUBJECT_SEPARATOR .. branch .. SUBJECT_SEPARATOR .. digits(attempt)
end

-- A call hash field of one of its branches; a unicast call's one branch is the empty branch.
local function branch_field(branch, name)
  return 'br:' .. branch .. ':' .. name
end

-- The call hash field holding a claimed attempt of a branch, as JSON.
local function attempt_field(branch, attempt)
  return 'att:' .. branch .. ':' .. digits(attempt)
end

-- The call hash field holding the id of the span of an attempt as its dispatch or redelivery gave it, claimed or not.
local function dispatched_field(branch, attempt)
  return 'dsp:' .. branch .. ':' .. digits(attempt)
end

-- The call hash field holding the Backend time an attempt's invocation was queued at.
local function queued_field(branch, attempt)
  return 'dsq:' .. branch .. ':' .. digits(attempt)
end

-- The call hash field holding when and with what outcome an attempt ended with nobody having claimed it, as JSON.
local function unclaimed_end_field(branch, attempt)
  return 'dse:' .. branch .. ':' .. digits(attempt)
end

-- When something living for `ttl` from `now` ends, or nil if that is beyond the times scripts hold exactly.
local function lease_end(now, ttl)
  if ttl > MAX_EXACT_INTEGER - now then
    return nil
  end
  return now + ttl
end

-- Ends the hold a reaper's claim has on an entry of `kind`: the entry is nobody's until the next claim of the kind.
local function release_hold(kind, id)
  redis.call('ZREM', keys.expiry_held(kind), id)
  redis.call('HDEL', keys.expiry_holders(kind), id)
end

-- Adds the entry of `kind` for `id` or moves it to `due`; the claim that held it no longer does, whatever instant
-- it was held until.
local function schedule_expiry(kind, due, id)
  redis.call('ZADD', keys.expiry(kind), due, id)
  release_hold(kind, id)
end

local function publish(channel, event)
  redis.call('PUBLISH', channel, cjson.encode(event))
end

local function publish_call_changed(call_id, state)
  publish(channels.call(call_id), {event = 'CallChanged', call_id = call_id, state = state})
end

local function registration_member(group, reg_id)
  return group .. MEMBER_SEPARATOR .. reg_id
end

-- What the members read reports of a registration besides its group, kept beside the op's members so that the read
-- fetches one hash and not one registration per member.
local function member_info(credits, node, lease_end)
  return credits .. MEMBER_SEPARATOR .. node .. MEMBER_SEPARATOR .. digits(lease_end)
end

-- The credits, node and lease end an entry holds, none when the entry is not of that shape.
local function parse_member_info(entry)
  local credits, node, lease_end = string.match(entry, '^(%d+)' .. MEMBER_SEPARATOR .. '([^' .. MEMBER_SEPARATOR .. ']+)' .. MEMBER_SEPARATOR .. '(%d+)$')
  if not credits then
    return nil
  end
  return tonumber(credits), node, tonumber(lease_end)
end

local function unindex_registration(reg_id)
  redis.call('ZREM', keys.regs_expiry(), reg_id)
  redis.call('HDEL', keys.regs_membership(), reg_id)
end

-- Indexes a registration for the sweep that deletes it once its lease ends, with the group and ops its members
-- entries name: the sweep announces their membership change even when Redis expired the registration itself.
local function index_registration(reg_id, group, ops, expires_at)
  redis.call('ZADD', keys.regs_expiry(), expires_at, reg_id)
  for _, op in ipairs(ops) do
    redis.call('SADD', keys.index_member_ops(), op)
  end
  redis.call('HSET', keys.regs_membership(), reg_id, cjson.encode({group, ops}))
end

-- Removes a registration's entry from the members of `op`, and the op from the index of ops with members once none is
-- left.
local function remove_member(op, group, reg_id)
  local members = keys.members(op)
  redis.call('ZREM', members, registration_member(group, reg_id))
  redis.call('HDEL', keys.member_info(op), reg_id)
  if redis.call('ZCARD', members) == 0 then
    redis.call('DEL', keys.member_info(op))
    redis.call('SREM', keys.index_member_ops(), op)
  end
end

-- Removes the members entries a registration listed, from the record the sweep keeps of them, so that a registration
-- whose hash expired natively leaves none behind.
local function remove_recorded_members(reg_id)
  local membership = redis.call('HGET', keys.regs_membership(), reg_id)
  if membership then
    local group, ops = unpack(cjson.decode(membership))
    for _, op in ipairs(ops) do
      remove_member(op, group, reg_id)
    end
  end
end

-- The revision numbers a contract stores, ascending.
local function stored_revisions(contract)
  local fields = redis.call('HGETALL', contract)
  local revisions = {}
  for i = 1, #fields, 2 do
    local revision = string.match(fields[i], '^rev:(%d+):hash$')
    if revision then
      table.insert(revisions, tonumber(revision))
    end
  end
  table.sort(revisions)
  return revisions
end

-- {revision, content hash, pushed_by, pushed_at, forced, change_summary}, or nil if the contract does not
-- store the revision.
local function revision_meta(contract, revision)
  local field = 'rev:' .. digits(revision)
  local hash = redis.call('HGET', contract, field .. ':hash')
  if not hash then
    return nil
  end
  local meta = cjson.decode(redis.call('HGET', contract, field .. ':meta'))
  return {revision, hash, meta.pushed_by, tonumber(meta.pushed_at), meta.forced, meta.change_summary}
end

-- The revision's meta followed by its descriptor set, or nil.
local function revision_with_descriptor_set(package, revision)
  local row = revision_meta(keys.contract(package), revision)
  if row then
    table.insert(row, redis.call('GET', keys.contract_blob(package, revision)))
  end
  return row
end

-- nil if a write expecting `expect_seq` may advance the contracts sequence, else the reply refusing it.
local function refuse_seq(expect_seq)
  local current = redis.call('GET', keys.contracts_seq()) or '0'
  if current ~= expect_seq then
    return {'seq_mismatch', tonumber(current)}
  end
  if tonumber(current) >= MAX_EXACT_INTEGER then
    return {'seq_exhausted'}
  end
  return nil
end

-- Advances the contracts sequence for a change of `package` and publishes it; returns the new sequence.
local function record_contract_change(package, channel)
  local seq = redis.call('INCR', keys.contracts_seq())
  redis.call('ZADD', keys.contracts_log(), seq, package)
  publish(channel, {event = 'ContractsChanged', seq = digits(seq)})
  return seq
end

-- The one branch of a unicast call.
local UNICAST = ''
-- The expiry entries a stopping attempt no longer has; its lease and stop grace run on.
local STOPPED_TIMERS = {'AttemptTimeout', 'Progress'}
-- Every expiry entry an attempt can have.
local ATTEMPT_ENTRIES = {'AttemptLease', 'AttemptTimeout', 'Progress', 'StopGrace'}
-- The expiry entries about a call itself, none of which a completed call needs.
local CALL_ENTRIES = {'Dispatch', 'Wait', 'CallDeadline', 'StreamIdle'}

-- The `Wait` entry of a call and its place among the calls its op has waiting, which a wake of the op lists.
local function stop_waiting(call_id, op)
  redis.call('ZREM', keys.expiry('Wait'), call_id)
  redis.call('ZREM', keys.calls_waiting(op), call_id)
end

local function remove_entries(kinds, id)
  for _, kind in ipairs(kinds) do
    redis.call('ZREM', keys.expiry(kind), id)
  end
end

local function decoded(json)
  if json then
    return cjson.decode(json)
  end
  return nil
end

-- Outcome details arrive as encoded bytes, empty when there are none.
local function details_of(encoded)
  if encoded == '' then
    return nil
  end
  return encoded
end

-- Whether a call whose `expires_at` field holds `expires_at` has expired by `now`: every read treats it as absent.
local function has_expired(expires_at, now)
  return expires_at ~= false and expires_at ~= nil and tonumber(expires_at) <= now
end

-- The member of the index of the calls in flight that stands for call `call_id` of `op`.
local function in_flight_member(op, call_id)
  return op .. MEMBER_SEPARATOR .. call_id
end

-- Indexes the queue of `op` and `group`, so that the counts of the cluster find it.
local function index_queue(op, group)
  redis.call('SADD', keys.index_queues(), op .. MEMBER_SEPARATOR .. group)
end

-- Deletes every key and index entry of a call, which must have expired.
local function purge_call(call_id)
  redis.call('DEL', keys.call(call_id), keys.result(call_id))
  redis.call('ZREM', keys.calls(), call_id)
  redis.call('ZREM', keys.calls_done(), call_id)
  redis.call('ZREM', keys.calls_expiry(), call_id)
  redis.call('ZREM', keys.results_expiry(), call_id)
end

-- The Dedup Record `name` as a table, or nil if there is none, it has expired by `now`, or it is IN_FLIGHT and its
-- call record is gone, as after a failover that lost it.
local function live_dedup(name, now)
  local f = redis.call('HMGET', keys.dedup(name), 'call_id', 'request_hash', 'state', 'cached', 'admitted_at',
    'expires_at')
  if not f[1] or has_expired(f[6], now) then
    return nil
  end
  if f[3] == 'IN_FLIGHT' and redis.call('EXISTS', keys.call(f[1])) == 0 then
    return nil
  end
  return {call_id = f[1], request_hash = f[2], state = f[3], cached = f[4], admitted_at = f[5], expires_at = f[6]}
end

-- Whether a call still holds the concurrency slots it took: its record exists, has not expired and is not completed.
local function holds_slot(call_id, now)
  local f = redis.call('HMGET', keys.call(call_id), 'state', 'expires_at')
  return f[1] ~= false and f[1] ~= 'COMPLETED' and not has_expired(f[2], now)
end

-- The quotas `admit` is told of, from the arguments from `first` on: a count, then per quota its kind, name, hex of
-- its key and two numbers.
local function parse_quotas(first)
  local quotas = {}
  for i = 1, tonumber(ARGV[first]) do
    local base = first + (i - 1) * 5
    quotas[i] = {kind = ARGV[base + 1], name = ARGV[base + 2], key = ARGV[base + 3], first = tonumber(ARGV[base + 4]),
      second = tonumber(ARGV[base + 5])}
  end
  return quotas
end

-- Checks the GCRA of every rate quota at `now` without consuming any: the keys with the arrival time each would be
-- left at, or nil and the reply that throttles the call.
local function check_rates(quotas, now)
  local taken = {}
  for _, quota in ipairs(quotas) do
    if quota.kind == 'rate' then
      local stored = redis.call('GET', keys.quota_rate(quota.key))
      local tat = now
      if stored then
        tat = math.max(tonumber(stored), now)
      end
      local allowed_from = tat - quota.second
      if now < allowed_from then
        return nil, {'throttled', quota.name, tonumber(digits(allowed_from - now))}
      end
      table.insert(taken, {quota.key, tat + quota.first})
    end
  end
  return taken, nil
end

local function consume_rates(taken)
  for _, rate in ipairs(taken) do
    local name = keys.quota_rate(rate[1])
    redis.call('SET', name, digits(rate[2]))
    redis.call('ZADD', keys.quota_rate_expiry(), rate[2], rate[1])
    set_native_expiry(name, rate[2])
  end
end

-- Removes the holders of the concurrency key from `slots` whose call no longer holds a slot; returns how many hold
-- one and how many it removed. A key left empty leaves the index of keys to sweep.
local function prune_slots(name, now)
  local slots = keys.quota_slots(name)
  local held, pruned = 0, 0
  for _, call_id in ipairs(redis.call('SMEMBERS', slots)) do
    if holds_slot(call_id, now) then
      held = held + 1
    else
      redis.call('SREM', slots, call_id)
      pruned = pruned + 1
    end
  end
  if held == 0 then
    redis.call('ZREM', keys.quota_slots_index(), name)
  end
  return held, pruned
end

-- The reply that throttles the call if a concurrency key is at its limit once its stale slots are pruned, else nil.
local function check_slots(quotas, now)
  for _, quota in ipairs(quotas) do
    if quota.kind == 'slots' then
      local held = prune_slots(quota.key, now)
      if held >= quota.first then
        return {'throttled', quota.name, 0}
      end
    end
  end
  return nil
end

local function take_slots(quotas, call_id, now)
  for _, quota in ipairs(quotas) do
    if quota.kind == 'slots' then
      redis.call('SADD', keys.quota_slots(quota.key), call_id)
      redis.call('ZADD', keys.quota_slots_index(), 'NX', now, quota.key)
    end
  end
end

-- One branch of a call as the transitions of its attempts read it, or nil if the call is unknown or has expired by
-- `now`, or has no such branch: the call's own fields, and the branch's state, attempts, queued invocation and
-- outcome as `state`, `current_attempt`, `inv`, `group`, `pending` and `outcome`. A unicast call is its one branch,
-- the empty one. A Broadcast that is dispatched has its branches named, and its own `state` follows from theirs.
local function load_call(call_id, now, branch)
  branch = branch or UNICAST
  local call = keys.call(call_id)
  local f = redis.call('HMGET', call, 'op', 'deadline', 'stop_grace', 'attempt_timeout', 'progress_interval',
    'cancel', 'deadline_applied', 'result_retention', branch_field(branch, 'state'), branch_field(branch, 'current_attempt'),
    branch_field(branch, 'inv'), branch_field(branch, 'group'), branch_field(branch, 'pending'),
    branch_field(branch, 'outcome'), 'expires_at', 'dedup', 'dedup_window', 'max_cached', 'admitted_at', 'wait_until',
    branch_field(branch, 'retries'), branch_field(branch, 'redeliveries'), branch_field(branch, 'begun'),
    'dispatch', 'branches', 'collect', 'decided', 'state', 'pattern', 'init', 'sampled', 'trace_id')
  if not f[1] or has_expired(f[15], now) or not f[9] then
    return nil
  end
  return {id = call_id, key = call, op = f[1], deadline = tonumber(f[2]), stop_grace = tonumber(f[3]),
    attempt_timeout = tonumber(f[4]), progress_interval = tonumber(f[5]), cancelled = f[6] ~= false,
    deadline_applied = f[7] ~= false, result_retention = tonumber(f[8]), state = f[9], current_attempt = tonumber(f[10]),
    inv = f[11], group = f[12], pending = decoded(f[13]), outcome = decoded(f[14]), dedup = f[16] or nil,
    dedup_window = tonumber(f[17]), max_cached = tonumber(f[18]), admitted_at = tonumber(f[19]),
    wait_until = tonumber(f[20]), retries = tonumber(f[21]) or 0, redeliveries = tonumber(f[22]) or 0,
    begun = tonumber(f[23]), branch = branch, broadcast = f[24] == 'BROADCAST',
    dispatched = f[25] ~= false, names = decoded(f[25]) or {}, rule = decoded(f[26]), decided = decoded(f[27]),
    call_state = f[28], pattern = f[29], init = f[30], sampled = f[31] == '1' and 1 or 0, trace_id = f[32] or ''}
end

-- The claimed attempts of the call, oldest first, each `{number, record}` with its record decoded.
local function claimed_attempts(call)
  local attempts = {}
  for number = 1, call.current_attempt do
    local json = redis.call('HGET', call.key, attempt_field(call.branch, number))
    if json then
      table.insert(attempts, {number = number, record = cjson.decode(json)})
    end
  end
  return attempts
end

local function claimed_attempt(attempts, branch, number)
  for _, attempt in ipairs(attempts) do
    if attempt.number == number then
      return attempt
    end
  end
  return nil
end

-- The claimed attempt while it has not ended, or nil.
local function live_attempt(attempts, branch, number)
  local attempt = claimed_attempt(attempts, branch, number)
  if attempt and not attempt.record.ended_at then
    return attempt
  end
  return nil
end

local function save_attempt(call, attempt)
  redis.call('HSET', call.key, attempt_field(call.branch, attempt.number), cjson.encode(attempt.record))
end

-- Puts the attempt in the set of its op's attempts running in its group, scored by the end of its lease, and keeps
-- the set no longer than its last lease: the members past their lease count for nothing.
local function enter_group(op, group, id, lease_expires_at)
  local set = keys.ginflight(op, group)
  redis.call('ZADD', set, digits(lease_expires_at), id)
  local last = redis.call('ZRANGE', set, -1, -1, 'WITHSCORES')
  set_native_expiry(set, tonumber(last[2]))
end

local function leave_group(call, attempt)
  redis.call('ZREM', keys.ginflight(call.op, attempt.record.group), attempt_id(call.id, call.branch, attempt.number))
end

-- Whether a member `call_id|branch|attempt` of a group set is a live attempt of a call that has not ended.
local function holds_group_place(member, now)
  local call_id, branch, number = string.match(member, '^([^|]*)|([^|]*)|(%d+)$')
  if not call_id then
    return false
  end
  local f = redis.call('HMGET', keys.call(call_id), 'state', 'expires_at', attempt_field(branch, tonumber(number)))
  if f[1] == false or f[1] == 'COMPLETED' or has_expired(f[2], now) or f[3] == false then
    return false
  end
  return cjson.decode(f[3]).ended_at == nil
end

-- How many attempts of `op` run in `group`: the members of its set whose lease has not passed and that still
-- hold their place. The others are removed, so a lost node never leaks a place and no sweep is needed.
local function running_in_group(op, group, now)
  local set = keys.ginflight(op, group)
  redis.call('ZREMRANGEBYSCORE', set, '-inf', digits(now))
  local held = 0
  for _, member in ipairs(redis.call('ZRANGE', set, 0, -1)) do
    if holds_group_place(member, now) then
      held = held + 1
    else
      redis.call('ZREM', set, member)
    end
  end
  return held
end

-- How many attempts of `op` run in `group` by their leases alone: the members of its set whose lease has not passed.
-- One command for the whole set, whatever its size, where `running_in_group` reads every member's call; for the
-- count a selection reads. It checks no call, so a member whose call is gone counts until its lease lapses; only the
-- exact count of a limited claim checks calls.
local function leased_in_group(op, group, now)
  return redis.call('ZCOUNT', keys.ginflight(op, group), '(' .. digits(now), '+inf')
end

-- Whether the call executed: YES when a responder's result won it; else UNKNOWN when one of its attempts may have
-- run its handler, a live attempt included, and NO when none did.
local function call_executed(won, attempts)
  if won then
    return 'YES'
  end
  for _, attempt in ipairs(attempts) do
    local outcome = attempt.record.outcome
    if not outcome or outcome.executed == 'YES' or outcome.executed == 'UNKNOWN' then
      return 'UNKNOWN'
    end
  end
  return 'NO'
end

-- The attempts a call has dispatched: the number of the last one, none before the first dispatch.
local function attempts_made(call)
  return call.begun
end

-- Whether an attempt of the call, current or not, has not ended.
local function has_live(attempts)
  for _, attempt in ipairs(attempts) do
    if not attempt.record.ended_at then
      return true
    end
  end
  return false
end

-- The expiry id of the call's branch: `call_id|branch`.
local function branch_id(call)
  return call.id .. SUBJECT_SEPARATOR .. call.branch
end

-- Moves the branch to `state`; a call that is not a dispatched Broadcast is its one branch and moves with it.
local function set_branch_state(call, state)
  redis.call('HSET', call.key, branch_field(call.branch, 'state'), state)
  if not call.dispatched then
    redis.call('HSET', call.key, 'state', state)
  end
  call.state = state
end

-- Announces the call's state if the call is its one branch; a Broadcast announces its own where its branches settle.
local function announce_state(call, state)
  if not call.dispatched then
    publish_call_changed(call.id, state)
  end
end

-- The outcome of an attempt that ended at its stop grace with no pending outcome to follow, which is so when it had
-- stopped for a retry.
local function stop_grace_outcome(reason)
  if reason == 'ATTEMPT_TIMEOUT' then
    return {code = 'DEADLINE_EXCEEDED'}
  end
  if reason == 'PROGRESS_TIMEOUT' then
    return {code = 'RESPONDER_FAILED'}
  end
  return {code = 'CANCELLED'}
end

-- The code and details of `source` as the outcome of the call, with what only the Backend knows.
local function call_outcome(call, attempts, source, won)
  return {code = source.code, details = source.details, executed = call_executed(won, attempts),
    attempts = digits(attempts_made(call))}
end

-- An outcome as scripts reply with it: nothing, or `code, executed, attempts, details`.
local function outcome_row(outcome)
  if not outcome then
    return {}
  end
  return {outcome.code, outcome.executed, tonumber(outcome.attempts or '0'), outcome.details or ''}
end

-- What the end of a call does to the Dedup Record it owns, applying the same rule as the Backend's `RecordEffect`: a
-- result that won with an OK or a declared error completes the record, cached when its `result_size` is within the
-- limit; any other end releases it. Returns when a completed record expires, which is no earlier than the call's
-- completion; nil if the record is released or the call does not own it.
local function settle_dedup(call, outcome, won, now, result_size)
  local record = keys.dedup(call.dedup)
  local owner = redis.call('HMGET', record, 'call_id', 'state')
  if owner[1] ~= call.id or owner[2] ~= 'IN_FLIGHT' then
    return nil
  end
  redis.call('ZREM', keys.dedup_inflight(), call.dedup)
  if not (won and (outcome.code == 'OK' or outcome.code == 'APP_ERROR' or outcome.code == 'INCOMPLETE')) then
    redis.call('DEL', record)
    return nil
  end
  local cached = '0'
  if result_size <= call.max_cached then
    cached = '1'
  end
  local expires_at = math.max(call.admitted_at + call.dedup_window, now)
  redis.call('HSET', record, 'state', 'COMPLETED', 'cached', cached, 'expires_at', digits(expires_at))
  redis.call('ZADD', keys.dedup_expiry(), expires_at, 'record:' .. call.dedup)
  set_native_expiry(record, expires_at)
  return expires_at
end

-- Deletes the invocation the call has queued, if any, with its queue expiry: its attempt ends at `now` with `ended`
-- as its outcome, nobody having claimed it.
local function dequeue(call, ended, now)
  if call.inv then
    redis.call('HSET', call.key, unclaimed_end_field(call.branch, call.current_attempt),
      cjson.encode({at = digits(now), group = call.group ~= '*' and call.group or nil,
        outcome = {code = ended.code, executed = ended.executed or 'EXECUTED_UNSPECIFIED',
        attempts = ended.attempts, details = ended.details}}))
    redis.call('ZREM', keys.queue(call.op, call.group), call.inv)
    redis.call('DEL', keys.inv(call.inv))
    redis.call('ZREM', keys.expiry('Queue'), attempt_id(call.id, call.branch, call.current_attempt))
    redis.call('HDEL', call.key, branch_field(call.branch, 'inv'), branch_field(call.branch, 'group'))
    call.inv = nil
    call.group = nil
  end
end

-- Removes the entry that makes the call's next attempt due: the call no longer backs off.
local function cancel_retry(call)
  redis.call('ZREM', keys.expiry('RetryDue'), branch_id(call))
end

-- Ends every attempt still live, once another attempt won, and tells each one's node to cancel it.
local function supersede_live_attempts(call, attempts, now)
  for _, attempt in ipairs(attempts) do
    if not attempt.record.ended_at then
      attempt.record.outcome = {code = 'CANCELLED', executed = 'UNKNOWN'}
      attempt.record.ended_at = digits(now)
      save_attempt(call, attempt)
      remove_entries(ATTEMPT_ENTRIES, attempt_id(call.id, call.branch, attempt.number))
      leave_group(call, attempt)
      publish(channels.node(attempt.record.node), {event = 'CancelAttempt', call_id = call.id, branch = call.branch,
        attempt = digits(attempt.number), reason = 'SUPERSEDED'})
    end
  end
end

-- Whether this run of the script ended a branch of a Broadcast: the call's watchers read each branch's end, even
-- when the end leaves the call's own state as it was.
local ended_a_branch = false
-- Whether it decided the Broadcast's outcome: that too is announced, though no branch ended with it.
local decided_by_this_step = false

-- Ends the branch with `source` as its outcome, deleting its queued invocation and its retry entry. A winning
-- result ends the attempts still live. A Broadcast's branch keeps the response of its winning result and what it
-- counts against the cache limit. Returns the outcome.
local function complete_branch(call, attempts, source, won, now, payload, result_size)
  if won then
    supersede_live_attempts(call, attempts, now)
  end
  local outcome = call_outcome(call, attempts, source, won)
  dequeue(call, won and {code = 'CANCELLED', executed = 'NO'} or outcome, now)
  cancel_retry(call)
  redis.call('HSET', call.key, branch_field(call.branch, 'state'), 'COMPLETED', branch_field(call.branch, 'outcome'),
    cjson.encode(outcome))
  if call.dispatched then
    redis.call('HSET', call.key, branch_field(call.branch, 'payload'), payload or '', branch_field(call.branch, 'size'),
      digits(result_size or 0))
    ended_a_branch = true
  end
  redis.call('HDEL', call.key, branch_field(call.branch, 'pending'))
  call.state = 'COMPLETED'
  call.outcome = outcome
  return outcome
end

-- How long the channels of a call that ended are kept, in microseconds.
local STREAM_RETENTION = 60000000

-- The exchange patterns that stream, by the numbers the call hash stores: 2 REQUEST_STREAM, 3 STREAM_REQUEST and
-- 4 CHANNEL.
local function streams(pattern)
  return pattern ~= nil and tonumber(pattern) ~= nil and tonumber(pattern) >= 2
end

-- Whether a streaming call has the channel of `direction`: a request stream only `down`, a stream request only `up`.
local function has_channel(pattern, direction)
  pattern = tonumber(pattern)
  if pattern == 4 then
    return true
  end
  if pattern == 2 then
    return direction == 'down'
  end
  return direction == 'up'
end

-- A call hash field of one of the call's stream channels.
local function stream_field(direction, name)
  return 's:' .. direction .. ':' .. name
end

-- Keeps `calls:node:{node}` right for a streaming call: the call is in the set of the node of the caller's stream
-- and of each node an attempt is leased to, and in none once it has ended. The nodes the call is in are a JSON list in
-- its `stream_nodes` field, so a node an attempt left is found without reading the sets.
local function reconcile_parties(call_id)
  local key = keys.call(call_id)
  local f = redis.call('HMGET', key, 'pattern', 'dispatch', 'state', 'caller_node', 'stream_nodes',
    branch_field(UNICAST, 'current_attempt'))
  if not streams(f[1]) or f[2] then
    return
  end
  local wanted, order = {}, {}
  local function want(node)
    if node and node ~= '' and not wanted[node] then
      wanted[node] = true
      table.insert(order, node)
    end
  end
  if f[3] ~= 'COMPLETED' then
    want(f[4])
    for number = 1, tonumber(f[6]) or 0 do
      local json = redis.call('HGET', key, attempt_field(UNICAST, number))
      if json then
        local attempt = cjson.decode(json)
        if not attempt.ended_at then
          want(attempt.node)
        end
      end
    end
  end
  local held = decoded(f[5]) or {}
  local kept = {}
  for _, node in ipairs(held) do
    if wanted[node] then
      kept[node] = true
    else
      redis.call('SREM', keys.calls_node(node), call_id)
    end
  end
  for _, node in ipairs(order) do
    if not kept[node] then
      redis.call('SADD', keys.calls_node(node), call_id)
    end
  end
  if #order == 0 then
    redis.call('HDEL', key, 'stream_nodes')
  else
    redis.call('HSET', key, 'stream_nodes', cjson.encode(order))
  end
end

-- The channels of a call that ended are kept for a retention, indexed for the sweep that deletes them, and expire by
-- themselves at the same time.
local function retain_streams(call, now)
  if not streams(call.pattern) then
    return
  end
  local due = lease_end(now, STREAM_RETENTION)
  if due then
    redis.call('ZADD', keys.streams_expiry(), due, call.id)
    set_native_expiry(keys.stream(call.id, 'up'), due)
    set_native_expiry(keys.stream(call.id, 'down'), due)
  end
end

-- The call a stream channel belongs to: `ended`, whether a responder `claimed` it, and the call's `idle` timeout in microseconds (nil for none), or nil
-- and the refusal to reply with when the call is unknown, does not stream, or has no such channel.
local function stream_call(call_id, direction, now)
  local f = redis.call('HMGET', keys.call(call_id), 'state', 'expires_at', 'pattern', 'dispatch', 'stream_idle')
  if not f[1] or has_expired(f[2], now) then
    return nil, {'unknown'}
  end
  if not streams(f[3]) or f[4] then
    return nil, {'not_streaming'}
  end
  if not has_channel(f[3], direction) then
    return nil, {'no_channel'}
  end
  return {ended = f[1] == 'COMPLETED', claimed = f[1] == 'RUNNING', idle = f[5]}
end

-- Ends the call with `outcome`, keeping its result: the response `payload` of a winning OK, else nothing. The call
-- and its result expire once kept for the call's result retention, and no sooner than the Dedup Record it owns
-- completes with; never, if that is beyond the times scripts hold exactly. `result_size` is what the result counts
-- against the record's cache limit; `completes_record` whether the outcome completes the record rather than
-- releases it. Deletes every entry of the call.
local function finish_call(call, outcome, completes_record, now, payload, result_size)
  local json = cjson.encode(outcome)
  redis.call('HSET', call.key, 'state', 'COMPLETED', 'outcome', json)
  redis.call('HDEL', call.key, 'forwarded_token')
  local result = keys.result(call.id)
  redis.call('SET', result, payload or '')
  local expires_at = lease_end(now, call.result_retention)
  if call.dedup then
    local kept_until = settle_dedup(call, outcome, completes_record, now, result_size or 0)
    if kept_until and expires_at and kept_until > expires_at then
      expires_at = kept_until
    end
  end
  if expires_at then
    redis.call('HSET', call.key, 'expires_at', digits(expires_at))
    redis.call('ZADD', keys.calls_expiry(), expires_at, call.id)
    redis.call('ZADD', keys.results_expiry(), expires_at, call.id)
    set_native_expiry(call.key, expires_at)
    set_native_expiry(result, expires_at)
  end
  remove_entries(CALL_ENTRIES, call.id)
  retain_streams(call, now)
  reconcile_parties(call.id)
  redis.call('ZREM', keys.calls_waiting(call.op), call.id)
  redis.call('ZREM', keys.calls_active(), call.id)
  redis.call('ZREM', keys.calls_by_op(), in_flight_member(call.op, call.id))
  redis.call('ZADD', keys.calls_done(), now, call.id)
  publish_call_changed(call.id, 'COMPLETED')
end

-- Ends the call, which is its one branch, with `source` as its outcome: see `complete_branch` and `finish_call`.
-- Returns the outcome.
local function complete_call(call, attempts, source, won, now, payload, result_size)
  local outcome = complete_branch(call, attempts, source, won, now, payload, result_size)
  finish_call(call, outcome, won or outcome.code == 'INCOMPLETE', now, payload, result_size)
  return outcome
end

-- Ends the branch of the call: a unicast call, which is its one branch, ends with it.
local function ends_branch(call, attempts, source, won, now, payload, result_size)
  if call.dispatched then
    return complete_branch(call, attempts, source, won, now, payload, result_size)
  end
  return complete_call(call, attempts, source, won, now, payload, result_size)
end

-- The first pending outcome wins: `source` becomes the pending outcome only if there is none. One set by an attempt
-- or progress timeout yields to an explicit cancel; one that is the end of another attempt, a declared error
-- apart, which a responder produced, yields to the call deadline.
local function offer_pending(call, attempts, source, yields_to_cancel, ends_another_attempt)
  if call.pending then
    return
  end
  local pending = call_outcome(call, attempts, source, false)
  if yields_to_cancel then
    pending.yields_to_cancel = '1'
  elseif ends_another_attempt and source.code ~= 'APP_ERROR' then
    pending.ends_another_attempt = '1'
  end
  call.pending = pending
  redis.call('HSET', call.key, branch_field(call.branch, 'pending'), cjson.encode(pending))
end

-- Whether the call deadline replaces `pending`: one set by an attempt or progress timeout, or the end of another
-- attempt that no responder produced.
local function yields_at_deadline(pending)
  return pending ~= nil and (pending.yields_to_cancel or pending.ends_another_attempt) and true or false
end

-- A pending outcome the call deadline replaces becomes the `DEADLINE_EXCEEDED` the call deadline decides at the
-- call deadline, whether or not the deadline was applied yet.
local function end_yielding_at_deadline(call, attempts, now)
  if yields_at_deadline(call.pending) and now >= call.deadline then
    call.pending = nil
    offer_pending(call, attempts, {code = 'DEADLINE_EXCEEDED'}, false)
  end
end

-- What a cancel offers as the pending outcome of a call or branch with a live attempt: a pending outcome a timer set
-- yields to it, unless the call deadline has come, which makes it the `DEADLINE_EXCEEDED` the deadline decides.
local function cancel_stopper(call, attempts, cancelled, now)
  end_yielding_at_deadline(call, attempts, now)
  if call.pending and call.pending.yields_to_cancel then
    call.pending = nil
  end
  return cancelled
end

-- Marks the live attempt stopping for `reason`, or gives it the later reason if it is stopping already, and tells its
-- node to cancel it.
local function stop_one(call, attempt, reason, now)
  local id = attempt_id(call.id, call.branch, attempt.number)
  if attempt.record.stopping then
    attempt.record.stopping.reason = reason
  else
    local stop_grace_due = call.stop_grace and lease_end(now, call.stop_grace)
    attempt.record.stopping = {reason = reason, since = digits(now)}
    remove_entries(STOPPED_TIMERS, id)
    if stop_grace_due then
      schedule_expiry('StopGrace', stop_grace_due, id)
    end
  end
  save_attempt(call, attempt)
  publish(channels.node(attempt.record.node), {event = 'CancelAttempt', call_id = call.id, branch = call.branch,
    attempt = digits(attempt.number), reason = reason})
end

-- Marks every live attempt stopping for `reason`, or gives one already stopping the later reason while it keeps its
-- start, and tells each attempt's node to cancel it. The call runs on, so its queued invocation and its retry are gone.
local function stop_live_attempts(call, attempts, reason, now)
  dequeue(call, {code = 'CANCELLED', executed = 'NO'}, now)
  cancel_retry(call)
  set_branch_state(call, 'RUNNING')
  for _, attempt in ipairs(attempts) do
    if not attempt.record.ended_at then
      stop_one(call, attempt, reason, now)
    end
  end
  announce_state(call, 'RUNNING')
end

-- What the transition this script makes led to, as moves report it: `nothing`, a `retry` after the outcome of the
-- attempt retried, or a `redelivery` in a group.
local led_to = {'nothing'}

-- The outcome of an attempt as a led_to names it: its outcome row, an execution it does not know being
-- unspecified.
local function retried_outcome_row(outcome)
  return {outcome.code, outcome.executed or 'EXECUTED_UNSPECIFIED', tonumber(outcome.attempts or '0'), outcome.details or ''}
end

-- Whether the branch backs off for a retry that is not due at `now`. The entry's own time is not the retry's once a
-- reaper has claimed it, so the retry's time is kept on the call.
local function retry_pending(view, now)
  if view.state ~= 'BACKOFF' then
    return false
  end
  local due = tonumber(redis.call('HGET', view.key, branch_field(view.branch, 'retry_due')))
  return due ~= nil and due > now
end

-- Sends the call to BACKOFF with its next attempt due at `at`: the attempt that ended, or never started, is followed
-- by the next number. `retried_after` is the outcome of that attempt, and `now` the time of the transition, which the
-- branch keeps with when the retry is due.
local function back_off(call, at, retried_after, now)
  local following, retries = call.current_attempt + 1, call.retries + 1
  local scheduled = decoded(redis.call('HGET', call.key, branch_field(call.branch, 'retry_log'))) or {}
  table.insert(scheduled, {attempt = following, scheduled_at = digits(now), due_at = digits(at)})
  redis.call('HSET', call.key, branch_field(call.branch, 'retry_log'), cjson.encode(scheduled))
  led_to = {'retry', retried_outcome_row(retried_after), following, tonumber(at)}
  set_branch_state(call, 'BACKOFF')
  redis.call('HSET', call.key, branch_field(call.branch, 'begun'), digits(call.begun),
    branch_field(call.branch, 'current_attempt'), digits(following), branch_field(call.branch, 'retries'), digits(retries),
    branch_field(call.branch, 'retry_due'), digits(at))
  redis.call('ZREM', keys.expiry('Dispatch'), call.id)
  stop_waiting(call.id, call.op)
  schedule_expiry('RetryDue', digits(at), branch_id(call))
  call.current_attempt, call.retries = following, retries
  announce_state(call, 'BACKOFF')
end

-- Queues the invocation of `attempt` in the group's queue until `queue_expires_at`, as the call's current attempt;
-- the group `*` is the op's unassigned queue, which only the registrations of `allowed_groups` (a JSON list, if
-- any) may claim from. A session to avoid may not claim it for a second, and a registration without the labels of
-- `prefer_labels` (a flat JSON list of names and values) may not claim it for `prefer_wait` microseconds.
local function record_dispatch(call, attempt, now, span)
  redis.call('HSET', call.key, dispatched_field(call.branch, attempt), span, queued_field(call.branch, attempt),
    digits(now))
  redis.call('HDEL', call.key, branch_field(call.branch, 'passed'))
  redis.call('HSET', call.key, branch_field(call.branch, 'current_attempt'), digits(attempt),
    branch_field(call.branch, 'begun'), digits(attempt))
  call.current_attempt, call.begun = attempt, attempt
end

local function enqueue_invocation(call, group, attempt, queue_expires_at, now, avoid, allowed_groups, span, prefer_labels, prefer_wait)
  record_dispatch(call, attempt, now, span)
  -- Fixed-width ids sort as they were issued, so invocations enqueued at the same time are taken in order.
  local inv_id = string.format('%016.0f', redis.call('INCR', keys.invs_seq()))
  redis.call('HSET', keys.inv(inv_id), 'call_id', call.id, 'branch', call.branch, 'attempt', digits(attempt),
    'enqueued_at', digits(now), 'expires_at', queue_expires_at, 'avoid_session', avoid or '')
  if allowed_groups and allowed_groups ~= '' then
    redis.call('HSET', keys.inv(inv_id), 'allowed_groups', allowed_groups)
  end
  if prefer_labels and prefer_labels ~= '' then
    redis.call('HSET', keys.inv(inv_id), 'prefer_labels', prefer_labels, 'prefer_wait', prefer_wait)
  end
  redis.call('ZADD', keys.queue(call.op, group), now, inv_id)
  index_queue(call.op, group)
  schedule_expiry('Queue', queue_expires_at, attempt_id(call.id, call.branch, attempt))
  set_branch_state(call, 'QUEUED')
  redis.call('HSET', call.key, branch_field(call.branch, 'inv'), inv_id, branch_field(call.branch, 'group'), group)
  publish(channels.queue(call.op, group), {event = 'Enqueued', op = call.op, group = group})
  announce_state(call, 'QUEUED')
  call.inv, call.group = inv_id, group
end

-- The part of a dispatch of a unicast call that is not the queueing: the call leaves the states the watchdogs of its
-- dispatch watch, and the preference it was dispatched with is kept on it for the invocations the Backend queues
-- again.
local function leave_for_dispatch(call, prefer_labels, prefer_wait)
  redis.call('ZREM', keys.expiry('Dispatch'), call.id)
  stop_waiting(call.id, call.op)
  cancel_retry(call)
  if prefer_labels ~= '' then
    redis.call('HSET', call.key, 'prefer_labels', prefer_labels, 'prefer_wait', prefer_wait)
  else
    redis.call('HDEL', call.key, 'prefer_labels', 'prefer_wait')
  end
end

-- Queues the next attempt at once in `group` until `queue_expires_at`.
local function redeliver(call, group, queue_expires_at, now, span)
  led_to = {'redelivery', group}
  local redeliveries = call.redeliveries + 1
  redis.call('HSET', call.key, branch_field(call.branch, 'redeliveries'), digits(redeliveries))
  call.redeliveries = redeliveries
  local prefer = redis.call('HMGET', call.key, 'prefer_labels', 'prefer_wait')
  enqueue_invocation(call, group, call.current_attempt + 1, queue_expires_at, now, nil, nil, span, prefer[1] or '', prefer[2])
end

-- What follows the end of an attempt, as the adapter sends it: `final`, `retry` at a time, or `redeliver` until a
-- queue expiry.
local function next_of(kind, at, span)
  return {kind = kind, at = tonumber(at), span = span}
end

-- Ends the call with `source` as the outcome of its attempt that has no claim: at once if no attempt is live, else as
-- its pending outcome while its live attempts stop.
local function end_call_by(call, attempts, source, now)
  if has_live(attempts) then
    offer_pending(call, attempts, source, false, true)
    stop_live_attempts(call, attempts, source.code, now)
  else
    ends_branch(call, attempts, source, false, now)
  end
end

-- Ends a live attempt with `ended` (code, executed, details) and applies what its end does to the call, current
-- attempt or not: a winning result completes the call; a pending outcome becomes final once no attempt is live; an
-- attempt that is no longer current ends only itself; the end of the current attempt follows `next`, with `source`
-- as the outcome it ends the call with.
local function end_attempt_and_call(call, attempts, attempt, ended, source, won, now, payload, result_size, upon)
  attempt.record.outcome = ended
  attempt.record.ended_at = digits(now)
  save_attempt(call, attempt)
  remove_entries(ATTEMPT_ENTRIES, attempt_id(call.id, call.branch, attempt.number))
  leave_group(call, attempt)
  if won then
    ends_branch(call, attempts, source, true, now, payload, result_size)
    return
  end
  end_yielding_at_deadline(call, attempts, now)
  if call.pending then
    if not has_live(attempts) then
      ends_branch(call, attempts, call.pending, false, now)
    end
    return
  end
  if attempt.number ~= call.current_attempt then
    return
  end
  if upon.kind == 'retry' then
    back_off(call, upon.at, attempt.record.outcome, now)
  elseif upon.kind == 'redeliver' then
    attempt.record.redelivered = true
    save_attempt(call, attempt)
    redeliver(call, attempt.record.group, digits(upon.at), now, upon.span)
  else
    end_call_by(call, attempts, source, now)
  end
end

-- Where a claimed attempt is in its life: RUNNING, STOPPING or ENDED.
local function attempt_phase(attempt)
  if attempt.record.ended_at then
    return 'ENDED'
  end
  if attempt.record.stopping then
    return 'STOPPING'
  end
  return 'RUNNING'
end

-- The state of a call and the phase of each of its attempts, taken before a transition so that `moved_since` can
-- tell what it moved.
local function observe(call, attempts)
  local phases = {}
  for _, attempt in ipairs(attempts) do
    phases[attempt.number] = attempt_phase(attempt)
  end
  return {state = call.state, phases = phases}
end

local function attempt_move_row(call, attempt, left, entered)
  local outcome = {}
  if entered == 'ENDED' then
    outcome = outcome_row(attempt.record.outcome)
  end
  return {call.branch, attempt.number, call.op, attempt.record.group, left, entered, outcome}
end

-- The exchange pattern of the call as a number, or its stored record when the call was admitted by a build that did
-- not write `pattern`, for the adapter to decode: a script cannot read a protobuf.
local function pattern_or_record(call)
  return tonumber(call.pattern) or call.init or 0
end

-- `made`, whose call it was (its op, exchange pattern and admission time), the call's state before and after, its
-- outcome, the attempts that moved, what the transition led to, whether the call's trace is sampled and its trace id
-- when it is, as the adapter reads them.
local function moved_call_row(made, left, entered, outcome, call, attempts_moved)
  return {made, call.op, pattern_or_record(call), call.admitted_at, left, entered, outcome_row(outcome), attempts_moved,
    led_to, call.sampled, call.trace_id}
end

-- The call is read from `call`, which `complete_call` keeps true: a completed call may be gone from Redis already.
local function move_row(made, left, call, attempts_moved)
  return moved_call_row(made, left, call.state, call.outcome, call, attempts_moved)
end

-- What a transition made of the call since `before`: its state and outcome and each attempt whose phase changed.
local function moved_since(call, attempts, before)
  local moves = {}
  for _, attempt in ipairs(attempts) do
    local left, entered = before.phases[attempt.number], attempt_phase(attempt)
    if left and left ~= entered then
      table.insert(moves, attempt_move_row(call, attempt, left, entered))
    end
  end
  return move_row('new', before.state, call, moves)
end

-- What a request reports that found its transition made already: the call and the attempts `involved` selects
-- stand where they are.
local function replayed(call, attempts, involved)
  local moves = {}
  for _, attempt in ipairs(attempts) do
    if involved(attempt) then
      local phase = attempt_phase(attempt)
      table.insert(moves, attempt_move_row(call, attempt, phase, phase))
    end
  end
  return move_row('replay', call.state, call, moves)
end

-- The outcome details of a branch the Collect Policy cancels: an encoded Outcome holding the detail code
-- COLLECT_SATISFIED.
local COLLECT_SATISFIED = 'COLLECT_SATISFIED'
local COLLECT_DETAILS = '\50\17COLLECT_SATISFIED'

local function append_moves(moves, row)
  for _, move in ipairs(row[8]) do
    table.insert(moves, move)
  end
end

-- Every branch of a dispatched Broadcast, as loaded now, in the order the dispatch named them.
local function branch_views(call, now)
  local views = {}
  for _, name in ipairs(call.names) do
    table.insert(views, load_call(call.id, now, name))
  end
  return views
end

-- The state of a dispatched Broadcast from the states of its branches.
local function derive_state(views)
  local all_terminal, running, queued = true, false, false
  for _, view in ipairs(views) do
    if view.state ~= 'COMPLETED' then
      all_terminal = false
    end
    if view.state == 'RUNNING' then
      running = true
    elseif view.state == 'QUEUED' then
      queued = true
    end
  end
  if all_terminal then
    return 'COMPLETED'
  end
  if running then
    return 'RUNNING'
  end
  if queued then
    return 'QUEUED'
  end
  return 'BACKOFF'
end

-- The decision the Collect Policy reaches from how many branches ended OK and how many ended at all: OK, INCOMPLETE,
-- or nil while the branches can still go either way.
local function decision(rule, views)
  local ok, terminal, total = 0, 0, #views
  for _, view in ipairs(views) do
    if view.state == 'COMPLETED' then
      terminal = terminal + 1
      if view.outcome and view.outcome.code == 'OK' then
        ok = ok + 1
      end
    end
  end
  if rule.kind == 'ALL' then
    if terminal == total then
      if ok == total then
        return 'OK'
      end
      return 'INCOMPLETE'
    end
  elseif rule.kind == 'FIRST_OK' then
    if ok >= 1 then
      return 'OK'
    end
    if terminal == total then
      return 'INCOMPLETE'
    end
  else
    if ok >= rule.n then
      return 'OK'
    end
    if ok + (total - terminal) < rule.n then
      return 'INCOMPLETE'
    end
  end
  return nil
end

-- Cancels a branch because the Collect Policy is decided: one with no live attempt ends at once, CANCELLED and not
-- executed; one with live attempts stops them with that outcome pending.
local function stop_for_collect(view, now, moves)
  if view.state == 'COMPLETED' then
    return
  end
  local attempts = claimed_attempts(view)
  local before = observe(view, attempts)
  local source = {code = 'CANCELLED', details = COLLECT_DETAILS}
  if has_live(attempts) then
    offer_pending(view, attempts, source, false)
    stop_live_attempts(view, attempts, COLLECT_SATISFIED, now)
  else
    complete_branch(view, attempts, source, false, now)
  end
  append_moves(moves, moved_since(view, attempts, before))
end

-- Fixes the call's outcome with the branch results as they stand: a branch that is terminal by its outcome, one that
-- is stopping by the outcome it takes when its attempts end, with the response of each winning result and what the
-- results count together against the cache limit.
local function decide(call, views, code)
  local attempts, size, executed = 0, 0, 'NO'
  for _, view in ipairs(views) do
    local outcome = view.outcome or view.pending or {code = 'UNSPECIFIED', executed = 'UNKNOWN', attempts = '0'}
    local stored = redis.call('HMGET', call.key, branch_field(view.branch, 'payload'), branch_field(view.branch, 'size'))
    redis.call('HSET', call.key, 'dec:' .. view.branch, cjson.encode(outcome), 'decp:' .. view.branch, stored[1] or '')
    attempts = attempts + tonumber(outcome.attempts or '0')
    size = size + tonumber(stored[2] or '0')
    if outcome.executed == 'YES' then
      executed = 'YES'
    elseif outcome.executed == 'UNKNOWN' and executed == 'NO' then
      executed = 'UNKNOWN'
    end
  end
  local decided = {outcome = {code = code, executed = executed, attempts = digits(attempts)}, size = digits(size)}
  redis.call('HSET', call.key, 'decided', cjson.encode(decided))
  call.decided = decided
  decided_by_this_step = true
  return decided
end

-- What a Broadcast is after a transition: the branches that moved, the call's decision if the Collect Policy has
-- reached it, and the call's completion once every branch is terminal. Returns the move the transition made.
local function conclude_broadcast(call, views, decided, now, before_state, moves)
  local state = derive_state(views)
  local outcome = nil
  if state == 'COMPLETED' then
    decided = decided or decide(call, views, 'INCOMPLETE')
    outcome = decided.outcome
    local completes = outcome.code == 'OK' or outcome.code == 'INCOMPLETE'
    finish_call(call, outcome, completes, now, '', tonumber(decided.size))
  elseif state ~= before_state or ended_a_branch or decided_by_this_step then
    redis.call('HSET', call.key, 'state', state)
    publish_call_changed(call.id, state)
  end
  call.state, call.outcome = state, outcome
  return move_row('new', before_state, call, moves)
end

-- Settles a dispatched Broadcast after a transition of one of its branches: applies the counting rule of its Collect
-- Policy to the branches' ends so far, cancelling the branches left once it decides.
local function settle_broadcast(call, now, moves)
  local views = branch_views(call, now)
  local decided = call.decided
  if not decided then
    local code = decision(call.rule, views)
    if code then
      for _, view in ipairs(views) do
        stop_for_collect(view, now, moves)
      end
      views = branch_views(call, now)
      decided = decide(call, views, code)
    end
  end
  return conclude_broadcast(call, views, decided, now, call.call_state, moves)
end

-- What a transition of the branch `call` made of its Broadcast, since `before`.
local function broadcast_moved(call, attempts, before, now)
  local moves = {}
  append_moves(moves, moved_since(call, attempts, before))
  return settle_broadcast(call, now, moves)
end

-- What a request reports that found its transition made already, for a Broadcast: the call stands where it is.
local function broadcast_standing(call, moves)
  local outcome = nil
  if call.call_state == 'COMPLETED' and call.decided then
    outcome = call.decided.outcome
  end
  return moved_call_row('replay', call.call_state, call.call_state, outcome, call, moves)
end

local REQUEST_SEPARATOR = '\30'

-- The parts of `text` between the occurrences of `separator`.
local function split_on(text, separator)
  local parts, from = {}, 1
  while true do
    local at = string.find(text, separator, from, true)
    if not at then
      table.insert(parts, string.sub(text, from))
      return parts
    end
    table.insert(parts, string.sub(text, from, at - 1))
    from = at + #separator
  end
end

-- A reservation hold as stored: whether it is confirmed, where its lease ends, the arrival a rate left before and
-- after the hold took its place (empty for a slot) and the requests that hold it.
local function encode_hold(hold)
  return table.concat({hold.confirmed and '1' or '0', digits(hold.lapses_at), hold.before and digits(hold.before) or '',
    hold.after and digits(hold.after) or '', table.concat(hold.requests, REQUEST_SEPARATOR)}, MEMBER_SEPARATOR)
end

local function decode_hold(value)
  local parts = split_on(value, MEMBER_SEPARATOR)
  return {confirmed = parts[1] == '1', lapses_at = tonumber(parts[2]), before = tonumber(parts[3]),
    after = tonumber(parts[4]), requests = parts[5] == '' and {} or split_on(parts[5], REQUEST_SEPARATOR)}
end

-- The hash and hold of `holder` under the quota key `hex`, a place of a concurrency key or of a rate; nothing when it
-- has none.
local function find_hold(hex, holder)
  for _, hash in ipairs({keys.resv_slots(hex), keys.resv_rates(hex)}) do
    local value = redis.call('HGET', hash, holder)
    if value then
      return hash, decode_hold(value)
    end
  end
  return nil, nil
end

-- Removes a hold, and the key from the index of keys with places once its last place is gone.
local function remove_hold(hash, hex, holder)
  redis.call('HDEL', hash, holder)
  if redis.call('EXISTS', keys.resv_slots(hex)) == 0 then
    redis.call('ZREM', keys.resv_index(), hex)
  end
end

-- Sets a rate key back to the arrival it had before a hold consumed it, if nobody has consumed it since.
local function restore_arrival(hex, after, before)
  local name = keys.quota_rate(hex)
  local stored = redis.call('GET', name)
  if not stored or tonumber(stored) ~= after then
    return
  end
  if before then
    redis.call('SET', name, digits(before))
    redis.call('ZADD', keys.quota_rate_expiry(), before, hex)
    set_native_expiry(name, before)
  else
    redis.call('DEL', name)
    redis.call('ZREM', keys.quota_rate_expiry(), hex)
  end
end

-- Whether the admission of the call is fenced at `now`.
local function is_fenced(call_id, now)
  local until_ = redis.call('GET', keys.fence(call_id))
  return until_ ~= false and tonumber(until_) > now
end

-- How the admission of calls of `op` stands at `now`: `open`, `closed` while the deletion of its contract holds its
-- closure, or `lapsed` once the lease passed and nobody reopened it, which an admission settles with the home shard.
local function op_closure_state(op, now)
  local until_ = redis.call('HGET', keys.op_closure(op), 'until')
  if until_ == false then
    return 'open'
  end
  return tonumber(until_) > now and 'closed' or 'lapsed'
end

-- The group room a gated step was given, as `{op .. MEMBER_SEPARATOR .. group = running elsewhere}`, from the
-- arguments from `first` on: whether there is one, where it ends, then a count and per entry op, group and count.
-- Nothing when the step has none; empty once it ended.
local function parse_room(first, now)
  if ARGV[first] ~= '1' then
    return nil
  end
  local room = {}
  if ARGV[first + 1] ~= '' and now >= tonumber(ARGV[first + 1]) then
    return room
  end
  for i = 1, tonumber(ARGV[first + 2]) do
    local base = first + 3 + (i - 1) * 3
    room[ARGV[base] .. MEMBER_SEPARATOR .. ARGV[base + 1]] = tonumber(ARGV[base + 2])
  end
  return room
end
