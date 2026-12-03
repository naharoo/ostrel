local function backend_now()
  return tonumber(ARGV[#ARGV])
end
-- Injected time is not Redis time, so a native expiry at an injected time would delete keys at random.
local function set_native_expiry(key, expires_at)
end
