#!/usr/bin/env bash
# M4 acceptance (docs/10-roadmap.md): MidgardCP's monster spawns must equal the map server's. A real map server
# (image from scripts/rathena-image.sh) starts with `dynamic_mobs: no`, so every permanent spawn is alive after
# loading; an NPC counts the monsters on every map (`getmapunits`, `getunitdata`), and
# crates/midgard-yaml/tests/spawn_oracle.rs reads the same NPC scripts and compares: the server's counters of spawn
# lines and spawned monsters exactly, and per map and monster never more than is alive (more can be alive: slaves
# that MVPs summon on spawn, monsters that scripts create in OnInit).
# Usage: scripts/check-spawns.sh [rathena-dir]   (KEEP=dir keeps the files)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC=$(cd "${1:-$ROOT/../ro-xAthena-HR}" && pwd)
IMAGE=$("$ROOT/scripts/rathena-image.sh" "$SRC")
docker compose -f "$ROOT/docker/docker-compose.dev.yml" up -d --wait mariadb >/dev/null
W=${KEEP:-$(mktemp -d)}
[[ -n ${KEEP:-} ]] || trap 'rm -rf "$W"' EXIT
mkdir -p "$W/tree"

for s in login ipban char map log; do
  k=${s}_server
  case $s in ipban | log) k=${s}_db ;; esac
  printf '%s_ip: mariadb\n%s_port: 3306\n%s_id: root\n%s_pw: root-dev\n%s_db: ragnarok_hr\n' "$k" "$k" "$k" "$k" "$k"
done >"$W/inter_conf.txt"
printf 'userid: s1\npasswd: p1\nchar_ip: 127.0.0.1\nmap_ip: 127.0.0.1\n' >"$W/map_conf.txt"

git -C "$SRC" archive HEAD db conf npc src/config src/custom | tar -x -C "$W/tree"
# The realm's rates (not in git) plus every spawn alive at start.
{ [[ -f $SRC/conf/import/rates_conf.txt ]] && cat "$SRC/conf/import/rates_conf.txt"; printf '\ndynamic_mobs: no\n'; } >"$W/tree/conf/import/rates_conf.txt"
cp "$W/map_conf.txt" "$W/tree/conf/import/map_conf.txt"

maps=$(sed -n 's/^map:[[:space:]]*\([^[:space:]/]*\).*/\1/p' "$W/tree/conf/maps_athena.conf")
{
  printf -- '-\tscript\tMidgardSpawnOracle\t-1,{\nOnInit:\n\tfreeloop(1);\n'
  i=0
  for m in $maps; do printf '\t.@maps$[%d] = "%s";\n' "$i" "$m"; i=$((i + 1)); done
  cat <<'NPC'
	for (.@m = 0; .@m < getarraysize(.@maps$); .@m++) {
		if (getmapusers(.@maps$[.@m]) < 0) continue; // listed but not loaded
		debugmes "MIDGARD_MAP " + .@maps$[.@m];
		.@n = getmapunits(BL_MOB, .@maps$[.@m], .@g);
		for (.@i = 0; .@i < .@n; .@i++) {
			getunitdata .@g[.@i], .@d;
			debugmes "MIDGARD_MOB " + .@maps$[.@m] + " " + .@d[UMOB_CLASS];
		}
		deletearray .@g;
	}
	debugmes "MIDGARD_SPAWN_DONE";
	end;
}
// Euphy's WoE controller (if loaded): the castle order behind the bits of $WOE_CONTROL.
-	script	MidgardWoeOracle	-1,{
OnInit:
	sleep 5000;
	.@n = getvariableofnpc(.total_castle, "WOE_CONTROL");
	for (.@i = 0; .@i < .@n; .@i++)
		debugmes "MIDGARD_WOE " + .@i + " " + getvariableofnpc(.Castles$[.@i], "WOE_CONTROL");
	debugmes "MIDGARD_WOE_DONE";
	end;
}
NPC
} >"$W/tree/npc/custom/midgard_spawn_oracle.txt"
printf '\nnpc: npc/custom/midgard_spawn_oracle.txt\n' >>"$W/tree/npc/scripts_custom.conf"

docker run --rm --network midgardcp-dev_default -m 4g \
  -v "$W/inter_conf.txt:/rathena/conf/import/inter_conf.txt:ro" -v "$W/map_conf.txt:/rathena/conf/import/map_conf.txt:ro" \
  -v "$W/tree/conf/import/rates_conf.txt:/rathena/conf/import/rates_conf.txt:ro" \
  -v "$W/tree/npc/custom/midgard_spawn_oracle.txt:/rathena/npc/custom/midgard_spawn_oracle.txt:ro" \
  -v "$W/tree/npc/scripts_custom.conf:/rathena/npc/scripts_custom.conf:ro" \
  "$IMAGE" sh -c 'timeout 300 ./map-server' >"$W/run.log" 2>&1 || true
grep -q MIDGARD_SPAWN_DONE "$W/run.log" || { tail -30 "$W/run.log"; echo "map server did not finish the dump"; exit 1; }
grep -q MIDGARD_WOE_DONE "$W/run.log" || { tail -30 "$W/run.log"; echo "map server did not finish the WoE dump"; exit 1; }
sed -n 's/.*MIDGARD_WOE \([0-9]*\) \([^ ]*\).*/\2/p' "$W/run.log" >"$W/woe"
if grep -q "Unknown setting" "$W/run.log"; then grep "Unknown setting" "$W/run.log"; echo "unknown config key"; exit 1; fi
sed -n 's/.*MIDGARD_MOB \([^ ]*\) \([0-9]*\).*/\1 \2/p' "$W/run.log" >"$W/oracle"
sed -n 's/.*MIDGARD_MAP \([^ ]*\).*/\1/p' "$W/run.log" >"$W/maps"
echo "$(wc -l <"$W/oracle" | tr -d ' ') monsters alive on $(echo "$maps" | wc -w | tr -d ' ') maps in $IMAGE"
# The map server's own counters ("Done loading … NPCs"): spawn lines and the monsters they create.
sets=$(sed -n "s/.*'\([0-9]*\)' Spawn sets.*/\1/p" "$W/run.log")
cached=$(sed -n "s/.*'\([0-9]*\)' Mobs Cached.*/\1/p" "$W/run.log")
not_cached=$(sed -n "s/.*'\([0-9]*\)' Mobs Not Cached.*/\1/p" "$W/run.log")
MIDGARD_SPAWN_SETS=$sets MIDGARD_SPAWN_MOBS=$((cached + not_cached)) \
MIDGARD_WOE_ORACLE="$W/woe" MIDGARD_SPAWN_ORACLE="$W/oracle" MIDGARD_SPAWN_MAPS="$W/maps" MIDGARD_SPAWN_ROOT="$W/tree" \
  cargo nextest run -p midgard-yaml --test spawn_oracle --no-capture 2>&1 | grep -E "spawn|woe|PASS|FAIL|panicked|differ|^  " | head -60
