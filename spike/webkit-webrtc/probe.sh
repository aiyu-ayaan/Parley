#!/bin/sh
# Spike only: run a dev Parley account on the probe page and print what the page reports.
#   probe.sh <parley binary> <report.json>
# The environment chooses the WebKitGTK (LD_LIBRARY_PATH) and the display.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
X="$(mktemp -d)"
mkdir -p "$X/config/parley-dev"
echo '[{"id":"a1","name":"Probe","color":"#25d366"}]' > "$X/config/parley-dev/accounts.json"
rm -f "$2"
python3 -I "$HERE/server.py" 8765 "$2" "$HERE/www" &
S=$!
sleep 1
(sleep 90) | XDG_CONFIG_HOME="$X/config" XDG_DATA_HOME="$X/data" PARLEY_URL=http://127.0.0.1:8765/ \
  timeout 80 "$1" --account a1 > "$X/stdout" 2> "$X/stderr" &
i=0
while [ ! -s "$2" ] && [ $i -lt 75 ]; do sleep 1; i=$((i + 1)); done
kill $S 2>/dev/null
echo "--- parley stderr (last 40 lines)"; tail -40 "$X/stderr"
echo "--- report"; cat "$2" 2>/dev/null || { echo "NO REPORT"; exit 1; }
