#!/usr/bin/env bash
# M2 end-to-end test (docs/10-roadmap.md): browser flow from the first start to a game account, then a real rAthena
# login server must accept that account.
#
# Needs Docker, cargo and pnpm (with `pnpm exec playwright install chromium` once). The login server is built from
# the committed state of RATHENA_DIR (default ../ro-xAthena-HR) by scripts/rathena-image.sh – never from binaries lying
# in the checkout, which can be older than the source. The CP uses a fresh database `midgard_e2e`; game accounts go
# to the dev database `ragnarok_hr` with a unique name per run.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
RATHENA_DIR=${RATHENA_DIR:-$ROOT/../ro-xAthena-HR}
PORT=${E2E_PORT:-18080}
LOGIN_PORT=${E2E_LOGIN_PORT:-56900}
COMPOSE=(docker compose -f "$ROOT/docker/docker-compose.dev.yml")
NETWORK=midgardcp-dev_default
WORK=$(mktemp -d)
SERVER_PID=

cleanup() {
  if [ -n "$SERVER_PID" ]; then kill "$SERVER_PID" 2>/dev/null || true; fi
  docker rm -f midgard-e2e-login >/dev/null 2>&1 || true
  "${COMPOSE[@]}" exec -T postgres psql -q -U midgard -d postgres \
    -c "DROP DATABASE IF EXISTS midgard_e2e WITH (FORCE)" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

IMAGE=$("$ROOT/scripts/rathena-image.sh" "$RATHENA_DIR")

echo "== dev databases"
"${COMPOSE[@]}" up -d --wait >/dev/null
"${COMPOSE[@]}" exec -T postgres psql -q -U midgard -d postgres \
  -c "DROP DATABASE IF EXISTS midgard_e2e WITH (FORCE)" -c "CREATE DATABASE midgard_e2e" >/dev/null

echo "== rAthena login server from $IMAGE (MD5 passwords, database ragnarok_hr)"
for s in login ipban char map log; do
  k=${s}_server
  case $s in ipban | log) k=${s}_db ;; esac
  printf '%s_ip: mariadb\n%s_port: 3306\n%s_id: root\n%s_pw: root-dev\n%s_db: ragnarok_hr\n' "$k" "$k" "$k" "$k" "$k"
done >"$WORK/inter_conf.txt"
printf 'use_MD5_passwords: yes\n' >"$WORK/login_conf.txt"
docker rm -f midgard-e2e-login >/dev/null 2>&1 || true
docker run -d --name midgard-e2e-login --network "$NETWORK" -p "127.0.0.1:$LOGIN_PORT:6900" \
  -v "$WORK/inter_conf.txt:/rathena/conf/import/inter_conf.txt:ro" \
  -v "$WORK/login_conf.txt:/rathena/conf/import/login_conf.txt:ro" "$IMAGE" ./login-server >/dev/null

echo "== build"
(cd "$ROOT/frontend" && pnpm -s build >/dev/null)
(cd "$ROOT" && cargo build -q --release -p midgard-server)
TARGET=$(cd "$ROOT" && cargo metadata --format-version 1 --no-deps |
  python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
BIN=$TARGET/release/midgardcp

echo "== midgardcp serve on :$PORT"
(cd "$ROOT" &&
  MIDGARD__DATABASE__URL="postgres://midgard:midgard-dev@127.0.0.1:55432/midgard_e2e" \
    MIDGARD__SERVER__BIND="127.0.0.1:$PORT" \
    MIDGARD__SERVER__PUBLIC_URL="http://127.0.0.1:$PORT" \
    MIDGARD__SECURITY__REQUIRE_2FA_FOR_ADMINS=true \
    NO_COLOR=1 exec "$BIN" --config config/midgard.dev.toml serve >"$WORK/serve.log" 2>&1) &
SERVER_PID=$!

for _ in $(seq 1 100); do
  if curl -sf "http://127.0.0.1:$PORT/readyz" >/dev/null && grep -q "SETUP TOKEN" "$WORK/serve.log"; then break; fi
  sleep 0.2
done
TOKEN=$(sed -n 's/.*SETUP TOKEN[^:]*: \([A-Za-z0-9_-]*\).*/\1/p' "$WORK/serve.log" | head -1)
[ -n "$TOKEN" ] || { cat "$WORK/serve.log"; echo "no setup token"; exit 1; }

for _ in $(seq 1 100); do
  if docker logs midgard-e2e-login 2>&1 | grep -q "login-server is ready"; then break; fi
  sleep 0.3
done

echo "== playwright"
(cd "$ROOT/frontend" && SETUP_TOKEN="$TOKEN" LOGIN_SERVER="127.0.0.1:$LOGIN_PORT" \
  MIDGARD_E2E_URL="http://127.0.0.1:$PORT" pnpm -s e2e)

echo "== login server log"
docker logs midgard-e2e-login 2>&1 | grep -iE "authentication accepted|invalid password|no char-server|refused" || true
