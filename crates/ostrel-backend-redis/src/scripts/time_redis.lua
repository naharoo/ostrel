-- The arguments the caller sent; a script reads an optional trailing argument only within this count.
local ARG_COUNT = #ARGV
local function backend_now()
  local time = redis.call('TIME')
  return tonumber(time[1]) * 1000000 + tonumber(time[2])
end
local function set_native_expiry(key, expires_at)
  redis.call('PEXPIREAT', key, math.ceil(expires_at / 1000))
end
