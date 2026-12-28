-- Each connection hands its scripts its own clock reading, and two scripts can run in the opposite order to their
-- readings, which Redis `TIME` never allows. The latest reading any script of the prefix was given is kept, and a
-- script given an earlier one runs at the latest.
-- The arguments the caller sent: the time appended after them is not one, so a script never reads it as an
-- optional argument it was not sent.
local ARG_COUNT = #ARGV - 1
local injected_now
local function backend_now()
  if not injected_now then
    local given = tonumber(ARGV[#ARGV])
    local latest = tonumber(redis.call('GET', INJECTED_TIME_KEY))
    if latest and latest >= given then
      injected_now = latest
    else
      redis.call('SET', INJECTED_TIME_KEY, string.format('%.0f', given))
      injected_now = given
    end
  end
  return injected_now
end
-- Injected time is not Redis time, so a native expiry at an injected time would delete keys at random.
local function set_native_expiry(key, expires_at)
end
