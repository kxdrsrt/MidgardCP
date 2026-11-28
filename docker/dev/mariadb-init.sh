#!/bin/bash
# Creates one database per realm with rAthena's schema, the MidgardCP companion tables and the
# midgard_ro / midgard_rw users (dev passwords). The HR database also gets OdinGuard's tables.
set -euo pipefail
sql() { mariadb -uroot -p"$MARIADB_ROOT_PASSWORD" "$@"; }
for realm in hr mlr; do
  db="ragnarok_$realm"
  sql -e "CREATE DATABASE IF NOT EXISTS \`$db\`"
  for f in main.sql logs.sql web.sql; do
    [ -f "/rathena/$realm/$f" ] && sql "$db" < "/rathena/$realm/$f"
  done
  sql "$db" < /companion/midgardcp_tables.sql
  enable='s/^-- \(GRANT .*`mail\)/\1/'
  if [ "$realm" = hr ] && [ -f /odinguard/odinguard.sql ]; then
    sql "$db" < /odinguard/odinguard.sql
    enable="$enable; s/^-- \(GRANT .*\`og_\)/\1/"
  fi
  sed -e "s/\`ragnarok\`/\`$db\`/g" -e "s/change-me-ro/ro-dev/; s/change-me-rw/rw-dev/" -e "$enable" \
      /companion/grants.sql | sql
done
