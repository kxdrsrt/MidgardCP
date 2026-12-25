#!/usr/bin/env bash
# M4 acceptance (docs/10-roadmap.md): MidgardCP's drop rates and monster experience must equal the map server's. A real map server (image
# from scripts/rathena-image.sh) loads an NPC that dumps `getmobdrops` for every monster; the Rust test
# crates/midgard-yaml/tests/drop_oracle.rs computes the same from the same files and compares every drop.
#
# Two runs: the realm's own rates (conf/import/rates_conf.txt from the working tree – it is not in git), and
# logarithmic drops plus a test mob_item_ratio.yml. Usage: scripts/check-drop-rates.sh [rathena-dir]
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC=$(cd "${1:-$ROOT/../ro-xAthena-HR}" && pwd)
IMAGE=$("$ROOT/scripts/rathena-image.sh" "$SRC")
docker compose -f "$ROOT/docker/docker-compose.dev.yml" up -d --wait mariadb >/dev/null
W=${KEEP:-$(mktemp -d)}
[[ -n ${KEEP:-} ]] || trap 'rm -rf "$W"' EXIT
mkdir -p "$W"

for s in login ipban char map log; do
  k=${s}_server
  case $s in ipban | log) k=${s}_db ;; esac
  printf '%s_ip: mariadb\n%s_port: 3306\n%s_id: root\n%s_pw: root-dev\n%s_db: ragnarok_hr\n' "$k" "$k" "$k" "$k" "$k"
done >"$W/inter_conf.txt"
printf 'userid: s1\npasswd: p1\nchar_ip: 127.0.0.1\nmap_ip: 127.0.0.1\n' >"$W/map_conf.txt"
cat >"$W/oracle.txt" <<'NPC'
-	script	MidgardDropOracle	-1,{
OnInit:
	freeloop(1);
	for (.@id = 1001; .@id < 4000; .@id++) callsub S_Dump, .@id;
	for (.@id = 20000; .@id < 22000; .@id++) callsub S_Dump, .@id;
	debugmes "MIDGARD_DROP_DONE";
	end;
S_Dump:
	if (getmonsterinfo(getarg(0), MOB_LV) == -1) return;
	debugmes "MIDGARD_EXP " + getarg(0) + " " + getmonsterinfo(getarg(0), MOB_BASEEXP) + " " + getmonsterinfo(getarg(0), MOB_JOBEXP) + " " + getmonsterinfo(getarg(0), MOB_MVPEXP);
	if (!getmobdrops(getarg(0))) return;
	for (.@i = 0; .@i < $@MobDrop_count; .@i++)
		debugmes "MIDGARD_DROP " + getarg(0) + " " + $@MobDrop_item[.@i] + " " + $@MobDrop_rate[.@i];
	return;
}
NPC
printf 'npc: npc/custom/midgard_drop_oracle.txt\n' >"$W/scripts_custom.conf"

RATES="$SRC/conf/import/rates_conf.txt"
cat > "$W/ratio_test.yml" <<'YML'
Header:
  Type: MOB_ITEM_RATIO_DB
  Version: 1
Body:
  - Item: Jellopy
    Ratio: 0
    List:
      Poring: true
  - Item: Red_Potion
    Ratio: 5000
YML

for variant in ${VARIANTS:-linear logarithmic}; do
  V="$W/$variant"
  mkdir -p "$V/tree"
  git -C "$SRC" archive HEAD db conf src/config src/custom | tar -x -C "$V/tree"
  { [[ -f $RATES ]] && cat "$RATES"; [[ $variant == logarithmic ]] && printf '\nitem_logarithmic_drops: yes\n'; true; } >"$V/tree/conf/import/rates_conf.txt"
  [[ $variant == logarithmic ]] && cp "$W/ratio_test.yml" "$V/tree/db/import/mob_item_ratio.yml"
  docker run --rm --network midgardcp-dev_default -m 3g \
    -v "$W/inter_conf.txt:/rathena/conf/import/inter_conf.txt:ro" -v "$W/map_conf.txt:/rathena/conf/import/map_conf.txt:ro" \
    -v "$V/tree/conf/import/rates_conf.txt:/rathena/conf/import/rates_conf.txt:ro" \
    -v "$V/tree/db/import/mob_item_ratio.yml:/rathena/db/import/mob_item_ratio.yml:ro" \
    -v "$W/oracle.txt:/rathena/npc/custom/midgard_drop_oracle.txt:ro" \
    -v "$W/scripts_custom.conf:/rathena/npc/scripts_custom.conf:ro" \
    "$IMAGE" sh -c 'timeout 180 ./map-server' >"$V/run.log" 2>&1 || true
  grep -q MIDGARD_DROP_DONE "$V/run.log" || { tail -30 "$V/run.log"; echo "$variant: map server did not finish the dump"; exit 1; }
  sed -n 's/.*MIDGARD_DROP \([0-9]* [0-9]* [0-9]*\).*/\1/p' "$V/run.log" >"$V/oracle"
  sed -n 's/.*MIDGARD_EXP \([0-9]* [0-9]* [0-9]* [0-9]*\).*/\1/p' "$V/run.log" >"$V/exp"
  echo "$variant: $(wc -l <"$V/oracle" | tr -d ' ') drops, $(wc -l <"$V/exp" | tr -d ' ') monsters from $IMAGE"
  # A misspelt key is only a warning in rAthena and would make both sides agree on the wrong formula.
  if grep -q "Unknown setting" "$V/run.log"; then grep "Unknown setting" "$V/run.log"; echo "$variant: unknown config key"; exit 1; fi
  expect_log=0; [[ $variant == logarithmic ]] && expect_log=1
  status=0
  MIDGARD_DROP_ORACLE="$V/oracle" MIDGARD_EXP_ORACLE="$V/exp" MIDGARD_DROP_ROOT="$V/tree" MIDGARD_DROP_EXPECT_LOG=$expect_log \
    cargo nextest run -p midgard-yaml --test drop_oracle --no-capture >"$V/test.log" 2>&1 || status=$?
  grep -E "monsters|PASS|FAIL|mismatch|server \[|panicked" "$V/test.log" | head -30
  [[ $status == 0 ]] || { echo "$variant: drop rates differ"; exit 1; }
done
