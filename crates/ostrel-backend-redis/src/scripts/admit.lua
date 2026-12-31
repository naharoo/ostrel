local call_id, op, init, timeout = ARGV[1], ARGV[2], ARGV[3], ARGV[4]
local dispatch_grace, attempt_timeout, progress_interval, stop_grace = ARGV[5], ARGV[6], ARGV[7], ARGV[8]
local result_retention, tenant, scope, client_id = ARGV[9], ARGV[10], ARGV[11], ARGV[12]
local dedup, request_hash, dedup_window, max_cached = ARGV[13], ARGV[14], ARGV[15], ARGV[16]
local group_limits, dispatch, exchange_pattern = ARGV[17], ARGV[18], ARGV[19]
local span, stream_idle, caller_node = ARGV[20], ARGV[21], ARGV[22]
local quotas = parse_quotas(23)
-- The user token of a call whose op forwards it follows the quotas: empty for none.
local forwarded_token = ARGV[24 + 5 * #quotas]
-- Whether the trace of the call is sampled, as `1` or `0`.
local sampled = ARGV[25 + 5 * #quotas]
-- The trace id of a sampled call, empty for a call that is not sampled.
local trace_id = ARGV[26 + 5 * #quotas]
-- The policy snapshot's call timeout in milliseconds and whether it encrypts payloads, as `1` or `0`.
local timeout_ms, encrypt = ARGV[27 + 5 * #quotas], ARGV[28 + 5 * #quotas]
-- How the step admits: as `admit` does (empty), `peek` to tell what admitting would come to and change nothing,
-- `placed` for a call whose quotas were reserved elsewhere, `attaching` for one that was also to attach to the call
-- holding its key.
local mode = ARG_COUNT >= 29 + 5 * #quotas and ARGV[29 + 5 * #quotas] or ''
local call = keys.call(call_id)
local now = backend_now()
if (mode == 'placed' or mode == 'attaching') and is_fenced(call_id, now) then
  return {'fenced'}
end
local admitted = redis.call('HMGET', call, 'init', 'timeout', 'dispatch_grace', 'expires_at', 'dedup', 'request_hash',
  'admitted_at', 'deadline')
if admitted[1] and not has_expired(admitted[4], now) then
  return {'exists', admitted[1], tonumber(admitted[2]), tonumber(admitted[3]), admitted[5] or '', admitted[6] or '',
    tonumber(admitted[7]), tonumber(admitted[8])}
end

local answer_key = keys.answer(call_id)
local answer = redis.call('HMGET', answer_key, 'kind', 'call_id', 'state', 'cached', 'init', 'timeout',
  'dispatch_grace', 'request_hash', 'expires_at')
if answer[1] and not has_expired(answer[9], now) then
  return {'answered', answer[1], answer[2], answer[3], answer[4], answer[5], tonumber(answer[6]), tonumber(answer[7]),
    answer[8]}
end

if mode == 'peek' or mode == 'attaching' then
  local held = dedup ~= '' and live_dedup(dedup, now) or nil
  if held then
    if mode == 'peek' then
      return {'key_held', held.call_id}
    end
  elseif mode == 'peek' then
    return {'open'}
  else
    return {'key_free'}
  end
end

local closure = op_closure_state(op, now)
if closure ~= 'open' then
  return {'op_closed', closure}
end

local deadline = lease_end(now, tonumber(timeout))
if not deadline then
  return {'timeout_beyond_time_range', now}
end

local rates, throttled = check_rates(quotas, now)
if throttled then
  return throttled
end

if dedup ~= '' then
  if not lease_end(now, tonumber(dedup_window)) then
    return {'dedup_window_beyond_time_range', now}
  end
  local held = live_dedup(dedup, now)
  if held then
    local kind = 'conflict'
    if held.request_hash == request_hash then
      kind = 'attached'
    end
    redis.call('HSET', answer_key, 'kind', kind, 'call_id', held.call_id, 'state', held.state, 'cached', held.cached,
      'init', init, 'timeout', timeout, 'dispatch_grace', dispatch_grace, 'request_hash', request_hash,
      'expires_at', digits(deadline))
    redis.call('ZADD', keys.dedup_expiry(), deadline, 'answer:' .. call_id)
    set_native_expiry(answer_key, tonumber(deadline))
    consume_rates(rates)
    if kind == 'attached' then
      return {'attached', held.call_id, held.state, held.cached}
    end
    return {'conflict', held.call_id}
  end
end

local dispatch_due = lease_end(now, tonumber(dispatch_grace))
if not dispatch_due then
  return {'beyond_time_range', now}
end
throttled = check_slots(quotas, now)
if throttled then
  return throttled
end
local unicast = ''
purge_call(call_id)
redis.call('HSET', call, 'op', op, 'init', init, 'admitted_at', digits(now), 'timeout', timeout, 'deadline', digits(deadline),
  'dispatch_grace', dispatch_grace, 'result_retention', result_retention, 'state', 'ADMITTED',
  branch_field(unicast, 'state'), 'ADMITTED', branch_field(unicast, 'current_attempt'), '1', branch_field(unicast, 'begun'), '0',
  branch_field(unicast, 'retries'), '0', branch_field(unicast, 'redeliveries'), '0',
  'tenant', tenant, 'scope', scope, 'client_id', client_id, 'pattern', exchange_pattern, 'span', span, 'sampled', sampled, 'trace_id', trace_id,
  'timeout_ms', timeout_ms, 'encrypt', encrypt)
if attempt_timeout ~= '' then
  redis.call('HSET', call, 'attempt_timeout', attempt_timeout)
end
if progress_interval ~= '' then
  redis.call('HSET', call, 'progress_interval', progress_interval)
end
if stop_grace ~= '' then
  redis.call('HSET', call, 'stop_grace', stop_grace)
end
if stream_idle ~= '' then
  redis.call('HSET', call, 'stream_idle', stream_idle)
end
if caller_node ~= '' then
  redis.call('HSET', call, 'caller_node', caller_node)
end
if forwarded_token ~= '' then
  redis.call('HSET', call, 'forwarded_token', forwarded_token)
end
if dispatch == 'BROADCAST' then
  redis.call('HSET', call, 'dispatch', dispatch)
end
if group_limits ~= '' then
  redis.call('HSET', call, 'group_limits', group_limits)
end
if dedup ~= '' then
  local record = keys.dedup(dedup)
  redis.call('DEL', record)
  redis.call('ZREM', keys.dedup_expiry(), 'record:' .. dedup)
  redis.call('HSET', record, 'call_id', call_id, 'request_hash', request_hash, 'state', 'IN_FLIGHT', 'cached', '',
    'admitted_at', digits(now))
  redis.call('ZADD', keys.dedup_inflight(), digits(now), dedup)
  redis.call('HSET', call, 'dedup', dedup, 'request_hash', request_hash, 'dedup_window', dedup_window,
    'max_cached', max_cached)
end
redis.call('ZADD', keys.expiry('Dispatch'), dispatch_due, call_id)
redis.call('ZADD', keys.expiry('CallDeadline'), deadline, call_id)
redis.call('ZADD', keys.calls_active(), 'NX', now, call_id)
redis.call('ZADD', keys.calls_by_op(), 'NX', 0, in_flight_member(op, call_id))
redis.call('ZADD', keys.calls(), 0, call_id)
consume_rates(rates)
take_slots(quotas, call_id, now)
reconcile_parties(call_id)
return {'admitted', now, deadline}
