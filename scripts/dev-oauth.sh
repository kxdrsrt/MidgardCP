#!/usr/bin/env bash
# Development: MidgardCP with all four sign-in buttons (Discord, Google, Apple, Steam), Stripe/PayPal/BTCPay/NOWPayments
# donations and Discord donor roles against a local stand-in (scripts/dev-oauth/mock_idp.py), so the flows can be clicked
# through without registering real apps.
# Apple gets a throwaway P-256 key. Never use this outside development.
# Usage: scripts/dev-oauth.sh [config]   (default config/midgard.dev.toml; MOCK_IDP_PORT=58111)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CONFIG=${1:-$ROOT/config/midgard.dev.toml}
PORT=${MOCK_IDP_PORT:-58111}
BASE="http://127.0.0.1:$PORT"
W=$(mktemp -d)
openssl ecparam -name prime256v1 -genkey -noout | openssl pkcs8 -topk8 -nocrypt -out "$W/apple.p8"
cargo build -q -p midgard-server --manifest-path "$ROOT/Cargo.toml"
TARGET=${CARGO_TARGET_DIR:-$(cargo metadata -q --format-version 1 --no-deps --manifest-path "$ROOT/Cargo.toml" \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')}
export DEV_STRIPE_KEY=sk_test_dev DEV_STRIPE_WEBHOOK=whsec_dev DEV_BTCPAY_HOOK=btcpay-dev DEV_NOWPAYMENTS_IPN=nowpayments-dev
MOCK_IDP_PORT=$PORT MOCK_STRIPE_WEBHOOK_SECRET=$DEV_STRIPE_WEBHOOK MOCK_BTCPAY_WEBHOOK_SECRET=$DEV_BTCPAY_HOOK \
  MOCK_NOWPAYMENTS_IPN_SECRET=$DEV_NOWPAYMENTS_IPN python3 "$ROOT/scripts/dev-oauth/mock_idp.py" &
MOCK=$!
trap 'kill $MOCK 2>/dev/null; rm -rf "$W"' EXIT
export DEV_OAUTH_SECRET=dev
export MIDGARD__OAUTH__DISCORD__CLIENT_ID=dev-discord MIDGARD__OAUTH__DISCORD__CLIENT_SECRET_ENV=DEV_OAUTH_SECRET \
  MIDGARD__OAUTH__DISCORD__ENDPOINT_BASE=$BASE
export MIDGARD__OAUTH__GOOGLE__CLIENT_ID=dev-google MIDGARD__OAUTH__GOOGLE__CLIENT_SECRET_ENV=DEV_OAUTH_SECRET \
  MIDGARD__OAUTH__GOOGLE__ENDPOINT_BASE=$BASE
export MIDGARD__OAUTH__APPLE__CLIENT_ID=dev.midgardcp.web MIDGARD__OAUTH__APPLE__TEAM_ID=DEVTEAM0001 \
  MIDGARD__OAUTH__APPLE__KEY_ID=DEVKEY0001 MIDGARD__OAUTH__APPLE__PRIVATE_KEY_FILE=$W/apple.p8 \
  MIDGARD__OAUTH__APPLE__ENDPOINT_BASE=$BASE
export MIDGARD__OAUTH__STEAM__ENDPOINT_BASE=$BASE
export MIDGARD__DONATIONS__STRIPE__SECRET_KEY_ENV=DEV_STRIPE_KEY MIDGARD__DONATIONS__STRIPE__WEBHOOK_SECRET_ENV=DEV_STRIPE_WEBHOOK \
  MIDGARD__DONATIONS__STRIPE__ENDPOINT_BASE=$BASE
export MIDGARD__DONATIONS__PAYPAL__CLIENT_ID=dev-paypal MIDGARD__DONATIONS__PAYPAL__CLIENT_SECRET_ENV=DEV_OAUTH_SECRET \
  MIDGARD__DONATIONS__PAYPAL__WEBHOOK_ID=WH-DEV MIDGARD__DONATIONS__PAYPAL__ENDPOINT_BASE=$BASE
export MIDGARD__DONATIONS__BTCPAY__URL=$BASE MIDGARD__DONATIONS__BTCPAY__STORE_ID=DEVSTORE \
  MIDGARD__DONATIONS__BTCPAY__API_KEY_ENV=DEV_OAUTH_SECRET MIDGARD__DONATIONS__BTCPAY__WEBHOOK_SECRET_ENV=DEV_BTCPAY_HOOK
export MIDGARD__DONATIONS__NOWPAYMENTS__API_KEY_ENV=DEV_OAUTH_SECRET \
  MIDGARD__DONATIONS__NOWPAYMENTS__IPN_SECRET_ENV=DEV_NOWPAYMENTS_IPN MIDGARD__DONATIONS__NOWPAYMENTS__ENDPOINT_BASE=$BASE
export MIDGARD__DONATIONS__DISCORD__GUILD_ID=4242 MIDGARD__DONATIONS__DISCORD__BOT_TOKEN_ENV=DEV_OAUTH_SECRET \
  MIDGARD__DONATIONS__DISCORD__ENDPOINT_BASE=$BASE/bot
"$TARGET/debug/midgardcp" --config "$CONFIG" serve
