#!/usr/bin/env bash
# Gives a fresh engine one project, one run and one finding, for the tests of the editor extensions.
set -euo pipefail
api="${T3PT_API:-http://127.0.0.1:8080}/api/v1"
post() { curl -fsS -X POST -H 'content-type: application/json' -d "$2" "$api/$1"; }
project=$(post projects '{"name":"Shop"}' | jq -re .id)
post "projects/$project/runs" '{"name":"first","max_cycles":1,"auto_start":false}' >/dev/null
post "projects/$project/findings" '{"title":"Order paid twice","description":"The second payment is accepted.","severity":"high","repro":["Pay","Go back","Pay again"]}' >/dev/null
