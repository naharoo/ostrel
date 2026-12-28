local now = backend_now()
local free = {}
for i = 1, tonumber(ARGV[1]) do
  local stored = redis.call('HMGET', keys.reg(ARGV[1 + i]), 'expires_at', 'advertised_credits', 'claimed')
  local credits = 0
  if stored[1] and tonumber(stored[1]) > now then
    credits = math.max(0, (tonumber(stored[2]) or 0) - (tonumber(stored[3]) or 0))
  end
  table.insert(free, credits)
end
return free
