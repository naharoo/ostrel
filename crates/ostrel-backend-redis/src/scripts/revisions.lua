local contract = keys.contract(ARGV[1])
local revisions = {}
for _, revision in ipairs(stored_revisions(contract)) do
  table.insert(revisions, revision_meta(contract, revision))
end
return revisions
