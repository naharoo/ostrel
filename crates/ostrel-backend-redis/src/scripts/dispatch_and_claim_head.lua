-- The dispatch's arguments are those of a dispatch of one unicast call to one group, then the claim's.
local call_id, branch, group = ARGV[1], ARGV[2], ARGV[3]
local attempt, queue_expires_at, avoid = tonumber(ARGV[4]), ARGV[5], ARGV[6]
local span, prefer_labels, prefer_wait = ARGV[10], ARGV[11], ARGV[12]
local claim_id, reg_id, session, node_id = ARGV[13], ARGV[14], ARGV[15], ARGV[16]
local lease_ttl, replay_window = tonumber(ARGV[17]), tonumber(ARGV[18])
-- How many entries of one queue the check for an older invocation passes over before it stops and says so.
local PASS_BOUND = tonumber(ARGV[19])
local continuation = ''

local now = backend_now()
-- What the keeper of the registration's credits decided, when it is not this shard: `granted`, `exhausted`, or
-- nothing for this shard's own copy to decide.
local credit = ARG_COUNT >= 20 and ARGV[20] or ''
-- The attempts of limited ops that run on other shards, when the step was given room.
local room = parse_room(21, now)
local lease_expires_at = lease_end(now, lease_ttl)
if not lease_expires_at then
  return {'beyond_time_range', now}
end
