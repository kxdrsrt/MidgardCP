#!/usr/bin/env bash
# Builds rAthena (login/char/map server, conf, db, npc) from the *committed* state of a checkout into a local image
# tagged with the commit, and prints the tag. Binaries lying in a checkout are not used: they may be older than the
# source (it happened). Usage: scripts/rathena-image.sh [rathena-dir] [packetver]
set -euo pipefail
SRC=$(cd "${1:-$(dirname "$0")/../../ro-xAthena-HR}" && pwd)
PACKETVER=${2:-20180620}
REV=$(git -C "$SRC" rev-parse --short HEAD)
NAME=$(basename "$SRC" | tr '[:upper:]' '[:lower:]')
TAG="midgard-rathena-$NAME:$REV-$PACKETVER"
if docker image inspect "$TAG" >/dev/null 2>&1; then
  echo "$TAG"
  exit 0
fi
CTX=$(mktemp -d)
trap 'rm -rf "$CTX"' EXIT
git -C "$SRC" archive HEAD | tar -x -C "$CTX"
cat >"$CTX/Dockerfile.midgard" <<DOCKERFILE
FROM alpine:3.23 AS build
RUN apk add --no-cache build-base zlib-dev mariadb-dev linux-headers bash
WORKDIR /rathena
COPY . .
# -j3: a wider build has been OOM-killing the dev database next to it.
RUN ./configure --enable-packetver=$PACKETVER && make -j3 server && strip login-server char-server map-server
FROM alpine:3.23
RUN apk add --no-cache mariadb-connector-c libstdc++ zlib pcre && mkdir -p /rathena/log
WORKDIR /rathena
COPY --from=build /rathena/login-server /rathena/char-server /rathena/map-server ./
COPY --from=build /rathena/conf ./conf
COPY --from=build /rathena/db ./db
COPY --from=build /rathena/npc ./npc
DOCKERFILE
echo "building $TAG (a few minutes)" >&2
docker build -q -f "$CTX/Dockerfile.midgard" -t "$TAG" "$CTX" >/dev/null
echo "$TAG"
