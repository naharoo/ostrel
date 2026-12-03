local MEMBER_SEPARATOR = '\31'
local SUBJECT_SEPARATOR = '|'

-- An integral Lua number as decimal digits; `..` and tostring would print large numbers in exponent form.
local function digits(number)
  return string.format('%.0f', number)
end

local function key(name)
  return P .. name
end

local keys = {
  contracts_seq = function() return key('contracts:seq') end,
  contracts_log = function() return key('contracts:log') end,
  contract = function(package) return key('contract:' .. package) end,
  contract_blob = function(package, revision)
    return key('contract:' .. package .. ':blob:' .. digits(revision))
  end,
  nodes = function() return key('nodes') end,
  node = function(node_id) return key('node:' .. node_id) end,
  reg = function(reg_id) return key('reg:' .. reg_id) end,
  regs = function() return key('regs') end,
  members = function(op) return key('members:' .. op) end,
  expiry = function(kind) return key('exp:' .. kind) end,
  call = function(call_id) return key('call:' .. call_id) end,
  calls_active = function() return key('calls:active') end,
  calls_done = function() return key('calls:done') end,
  invs_seq = function() return key('invs:seq') end,
  inv = function(inv_id) return key('inv:' .. inv_id) end,
  queue = function(op, group) return key('q:' .. op .. ':' .. group) end,
  claim = function(claim_id) return key('claim:' .. claim_id) end,
}

-- The notification channels of the calls and queues a script finds in the state it reads.
local channels = {
  call = function(call_id) return key('call:' .. call_id) end,
  queue = function(op, group) return key('queue:' .. op .. ':' .. group) end,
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

-- When something living for `ttl` from `now` ends, or nil if that is beyond the times scripts hold exactly.
local function lease_end(now, ttl)
  local ends = now + ttl
  if ends > MAX_EXACT_INTEGER then
    return nil
  end
  return ends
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
