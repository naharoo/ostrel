local held = live_dedup(ARGV[1], backend_now())
if not held then
  return {'absent'}
end
local expires_at = {}
if held.expires_at then
  expires_at = {tonumber(held.expires_at)}
end
return {'record', held.call_id, held.request_hash, held.state, held.cached, tonumber(held.admitted_at), expires_at}
