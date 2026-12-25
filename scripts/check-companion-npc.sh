#!/usr/bin/env bash
# Loads companion/npc/*.txt into a real map server (image from scripts/rathena-image.sh, dev MariaDB) and fails if
# the script parser reports an error in them, and measures the courier's claim (scripts/npc-tests). Usage: scripts/check-companion-npc.sh [rathena-dir]
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
IMAGE=$("$ROOT/scripts/rathena-image.sh" "${1:-$ROOT/../ro-xAthena-HR}")
docker compose -f "$ROOT/docker/docker-compose.dev.yml" up -d --wait mariadb >/dev/null
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
for s in login ipban char map log; do
  k=${s}_server
  case $s in ipban | log) k=${s}_db ;; esac
  printf '%s_ip: mariadb\n%s_port: 3306\n%s_id: root\n%s_pw: root-dev\n%s_db: ragnarok_hr\n' "$k" "$k" "$k" "$k" "$k"
done >"$W/inter_conf.txt"
printf 'userid: s1\npasswd: p1\nchar_ip: 127.0.0.1\nmap_ip: 127.0.0.1\n' >"$W/map_conf.txt"
docker run --rm "$IMAGE" cat npc/scripts_custom.conf >"$W/scripts_custom.conf"
MOUNTS=()
for f in "$ROOT"/companion/npc/*.txt "$ROOT"/scripts/npc-tests/*.txt; do
  printf '\nnpc: npc/custom/%s\n' "$(basename "$f")" >>"$W/scripts_custom.conf"
  MOUNTS+=(-v "$f:/rathena/npc/custom/$(basename "$f"):ro")
done
docker run --rm --network midgardcp-dev_default -m 3g \
  -v "$W/inter_conf.txt:/rathena/conf/import/inter_conf.txt:ro" -v "$W/map_conf.txt:/rathena/conf/import/map_conf.txt:ro" \
  -v "$W/scripts_custom.conf:/rathena/npc/scripts_custom.conf:ro" "${MOUNTS[@]}" \
  "$IMAGE" sh -c 'timeout 120 ./map-server' >"$W/run.log" 2>&1 || true
grep -q "Done loading '[0-9]*' NPCs" "$W/run.log" || { tail -20 "$W/run.log"; echo "map server did not finish loading"; exit 1; }
if grep -q "npc/custom/midgardcp_" "$W/run.log"; then
  grep -B2 -A8 "npc/custom/midgardcp_" "$W/run.log"
  echo "FAIL ($IMAGE)"
  exit 1
fi
# The courier's claim: ROW_COUNT() on the script connection must be 1 for the first UPDATE and 0 for the second.
line=$(grep -o "MIDGARDCP-COURIER-TEST.*" "$W/run.log" || true)
echo "${line:-MIDGARDCP-COURIER-TEST did not run}"
[[ $line == *"first=1 second=0 state=claimed char=150001"* ]] || { echo "FAIL: courier claim"; exit 1; }
echo "ok: $(ls "$ROOT"/companion/npc/*.txt | wc -l | tr -d ' ') companion script(s) load without errors in $IMAGE"
