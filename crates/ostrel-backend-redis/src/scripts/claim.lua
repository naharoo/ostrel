local claim_key = keys.claim(claim_id)
local request = cjson.encode({reg_id, session, node_id, ARGV[5], ARGV[6], continuation})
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
    return {'claimed', tonumber(claim.lease_expires_at), rows, claim.continuation, claim.passed_over and 1 or 0}
  end
end
if mode == 'replay' then
  return {'none'}
end

local function select_and_start()
-- Rounds: each takes the oldest claimable invocation of every op of the registration, oldest first, so a busy
-- op cannot starve another.
if registration[1] == session and tonumber(registration[2]) > now then
  local group, ops, labels = registration[3], cjson.decode(registration[4]), cjson.decode(registration[5])
  local served = {}
  for _, op in ipairs(ops) do
    served[keys.queue(op, group)] = true
    served[keys.queue(op, '*')] = true
  end
  for queue in pairs(positions) do
    if not served[queue] then
      return {'not_served'}
    end
  end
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
      local scan = scans[head.queue]
      scan.head, scan.last, scan.pos = nil, {head.score, head.inv_id}, scan.pos - 1
    end
  end

  local stopped = false
  for _, scan in pairs(scans) do
    if scan.reading == 'bound' then
      stopped = true
    end
  end
  if stopped then
    local left = {}
    for queue, position in pairs(positions) do
      left[queue] = position
    end
    for queue, scan in pairs(scans) do
      if scan.reading == 'ended' then
        left[queue] = 'e'
      elseif scan.last then
        left[queue] = scan.last
      end
    end
    next_continuation = cjson.encode({r = reg_id, q = left})
  end
end
end

if room then
  dry_run = true
  local dried = select_and_start()
  dry_run = false
  if dried then
    return dried
  end
  local named = {}
  for op in pairs(wanting) do
    table.insert(named, op)
  end
  if #named > 0 then
    table.sort(named)
    return {'wanting', registration[3], named}
  end
  rows, claimed, next_continuation, scans, running, kept_from_the_session = {}, {}, '', {}, {}, false
end
local refused = select_and_start()
if refused then
  return refused
end
if #rows > 0 then
  redis.call('HINCRBY', keys.reg(reg_id), 'claimed', #rows)
end
redis.call('SET', claim_key, cjson.encode({request = request, claimed_at = digits(now),
  lease_expires_at = digits(lease_expires_at), attempts = claimed, continuation = next_continuation,
  passed_over = kept_from_the_session}))
set_native_expiry(claim_key, now + replay_window)
return {'claimed', lease_expires_at, rows, next_continuation, kept_from_the_session and 1 or 0}
