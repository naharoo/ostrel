local batch, retention = tonumber(ARGV[1]), tonumber(ARGV[2])
local cutoff = backend_now() - retention
local stream = keys.audit()
redis.call('ZREMRANGEBYSCORE', keys.audit_ids(), '-inf', digits(cutoff))
local deleted = 0
for _, entry in ipairs(redis.call('XRANGE', stream, '-', '+', 'COUNT', batch)) do
  if tonumber(stream_fields(entry[2]).t) > cutoff then
    break
  end
  redis.call('XDEL', stream, entry[1])
  deleted = deleted + 1
end
return {'swept', deleted}
