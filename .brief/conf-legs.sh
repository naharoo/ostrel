set -u
cd /work
for lang in ts python; do
  echo "=== sdk-conformance $lang"
  just sdk-conformance "$lang" > "/work/.brief/conf-$lang.log" 2>&1
  echo "$lang exit=$?"
  tail -4 "/work/.brief/conf-$lang.log"
done
