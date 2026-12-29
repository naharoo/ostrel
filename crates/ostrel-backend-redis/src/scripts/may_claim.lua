local reg_id, session = ARGV[1], ARGV[2]
local now = backend_now()
local stored = redis.call('HMGET', keys.reg(reg_id), 'session', 'expires_at', 'group', 'ops')
if stored[1] ~= session or not stored[2] or tonumber(stored[2]) <= now then
  return 1
end
for _, op in ipairs(cjson.decode(stored[4])) do
  if redis.call('EXISTS', keys.queue(op, stored[3])) == 1 or redis.call('EXISTS', keys.queue(op, '*')) == 1 then
    return 1
  end
end
return 0
