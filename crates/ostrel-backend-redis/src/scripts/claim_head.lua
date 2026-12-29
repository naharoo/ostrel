local claim_id, reg_id, session, node_id = ARGV[1], ARGV[2], ARGV[3], ARGV[4]
local max, lease_ttl, replay_window = tonumber(ARGV[5]), tonumber(ARGV[6]), tonumber(ARGV[7])
-- How many entries of one queue a claim passes over, skipped or deleted as stale, before it stops and says so.
local PASS_BOUND = tonumber(ARGV[8])
-- Where the claim before this one of the same chain left each queue (a JSON object, empty for none); a claim that
-- stops at the bound hands it out, updated, for the next.
local continuation = ARGV[9]

local now = backend_now()
-- `claim` makes the claim; `replay` answers only what the claim was answered when it was made, writing nothing.
local mode = ARG_COUNT >= 10 and ARGV[10] or ''
-- The attempts of limited ops that run on other shards, when the claim was given room.
local room = parse_room(11, now)
local lease_expires_at = lease_end(now, lease_ttl)
if not lease_expires_at then
  return {'beyond_time_range', now}
end
