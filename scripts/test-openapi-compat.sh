#!/usr/bin/env bash
# Self-test for check-openapi-compat.py: breaking mutations must fail, additive ones pass.
set -euo pipefail
cd "$(dirname "$0")/.."
spec=docs/openapi.json
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0

# mutate NAME PYBODY: PYBODY edits dict `d` (the parsed spec) in place.
mutate() {
  python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1]))
exec(sys.argv[3])
json.dump(d, open(sys.argv[2], "w"))
' "$spec" "$tmp/$1.json" "$2"
}

# expect NAME EXIT-CODE
expect() {
  local rc=0
  python3 -I scripts/check-openapi-compat.py "$spec" "$tmp/$1.json" >"$tmp/$1.out" || rc=$?
  if [ "$rc" -ne "$2" ]; then
    echo "FAIL $1: expected exit $2, got $rc"; cat "$tmp/$1.out"; fail=1
  else
    echo "ok   $1 (exit $rc)"
  fi
}

mutate remove_path 'del d["paths"]["/api/v1/devices"]'
mutate remove_response_prop '
s = d["components"]["schemas"]["DeviceItem"]
del s["properties"][next(iter(s["properties"]))]'
mutate response_prop_optional '
s = d["components"]["schemas"]["DeviceItem"]
s["required"] = s["required"][1:]'
mutate request_prop_required '
s = d["components"]["schemas"]["CreateWebhookRequest"]
p = next(k for k in s["properties"] if k not in s.get("required", []))
s["required"] = s.get("required", []) + [p]'
# The spec has no enum today, so the enum case derives its own base/head pair.
python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1]))
d["components"]["schemas"]["Probe"] = {"type": "string", "enum": ["a", "flagged"]}
d["components"]["schemas"]["DeviceItem"]["properties"]["probe"] = {"$ref": "#/components/schemas/Probe"}
json.dump(d, open(sys.argv[2] + "/enum_base.json", "w"))
d["components"]["schemas"]["Probe"]["enum"] = ["a"]
json.dump(d, open(sys.argv[2] + "/enum_head.json", "w"))
' "$spec" "$tmp"
rc=0
python3 -I scripts/check-openapi-compat.py "$tmp/enum_base.json" "$tmp/enum_head.json" >"$tmp/enum.out" || rc=$?
if [ "$rc" -eq 1 ] && grep -q 'enum Probe value flagged' "$tmp/enum.out"; then echo "ok   remove_enum_value (exit 1)"; else echo "FAIL remove_enum_value (exit $rc)"; fail=1; fi
mutate add_path 'd["paths"]["/api/v1/zz-new"] = {"get": {"responses": {"200": {"description": "x"}}}}'
mutate add_response_prop '
s = d["components"]["schemas"]["DeviceItem"]
s["properties"]["zz_new_field"] = {"type": "string"}'
mutate remove_method '
p = d["paths"]["/api/v1/action-runs"]
del p["get"]'
mutate remove_param '
d["paths"]["/api/v1/action-runs"]["get"]["parameters"].pop(0)'
mutate remove_response_code '
del d["paths"]["/api/v1/action-runs"]["get"]["responses"]["200"]'
mutate type_change '
d["components"]["schemas"]["AgentBody"]["properties"]["version"]["type"] = "integer"'
mutate remove_oneof_prop '
del d["components"]["schemas"]["AgentBody"]["properties"]["version"]'
mutate remove_latest_release_prop '
s = d["components"]["schemas"]["LatestRelease"]["properties"]
del s["seq"]'
mutate rename_prop '
s = d["components"]["schemas"]["AgentBody"]["properties"]
s["version_renamed"] = s.pop("version")'

expect remove_path 1
expect remove_method 1
expect remove_param 1
expect remove_response_code 1
expect type_change 1
expect remove_oneof_prop 1
expect rename_prop 1
expect remove_latest_release_prop 1
expect remove_response_prop 1
expect response_prop_optional 1
expect request_prop_required 1
expect add_path 0
expect add_response_prop 0

# identity must pass
python3 -I scripts/check-openapi-compat.py "$spec" "$spec" || fail=1

[ "$fail" -eq 0 ] && echo "openapi compat self-test passed"
exit "$fail"
