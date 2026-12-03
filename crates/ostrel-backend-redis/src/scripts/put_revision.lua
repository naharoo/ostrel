local package, content_hash, descriptor_set = ARGV[1], ARGV[2], ARGV[3]
local pushed_by, forced, change_summary = ARGV[4], ARGV[5], ARGV[6]
local expect_seq, channel = ARGV[7], ARGV[8]
local contract = keys.contract(package)
local latest = tonumber(redis.call('HGET', contract, 'latest'))
local deleted = redis.call('HGET', contract, 'deleted') == '1'
if latest and not deleted
  and redis.call('HGET', contract, 'rev:' .. digits(latest) .. ':hash') == content_hash then
  return {'unchanged', latest}
end
local refused = refuse_seq(expect_seq)
if refused then
  return refused
end
local revision = (latest or 0) + 1
if revision > MAX_REVISION then
  return {'revisions_exhausted'}
end
local field = 'rev:' .. digits(revision)
local meta = {
  pushed_by = pushed_by,
  pushed_at = digits(backend_now()),
  forced = forced,
  change_summary = change_summary,
}
redis.call('HSET', contract, 'latest', digits(revision), 'deleted', '0',
  field .. ':hash', content_hash, field .. ':meta', cjson.encode(meta))
redis.call('SET', keys.contract_blob(package, revision), descriptor_set)
local seq = record_contract_change(package, channel)
return {'written', seq, revision}
