local call_id, branch, number = ARGV[1], ARGV[2], tonumber(ARGV[3])
local identity = redis.sha1hex(ARGV[4])
local wins = ARGV[5] == '1'
local when_running = {code = ARGV[6], executed = ARGV[7], details = details_of(ARGV[8])}
local when_stopping = {code = ARGV[9], executed = ARGV[10], details = details_of(ARGV[11])}
local payload = ARGV[12]
local result_size = tonumber(ARGV[13])

local now = backend_now()
local call = load_call(call_id, now)
if not call then
  return {'gone'}
end
local attempts = claimed_attempts(call)
local attempt = claimed_attempt(attempts, branch, number)
if not attempt then
  return {'gone'}
end
if attempt.record.accepted == identity then
  return {'accepted', replayed(call, attempts, function(other) return other == attempt end)}
end
if call.outcome then
  return {'already_completed'}
end
if attempt.record.ended_at then
  return {'gone'}
end
local ended = when_running
if attempt.record.stopping then
  ended = when_stopping
end
local before = observe(call, attempts)
attempt.record.accepted = identity
end_attempt_and_call(call, attempts, attempt, ended, ended, wins, now, payload, result_size)
return {'accepted', moved_since(call, attempts, before)}
