#!/bin/sh
# One-command local development: Postgres (Docker) + CoMind server on http://localhost:8787.
set -eu
cd "$(dirname "$0")/.."

if docker compose version >/dev/null 2>&1; then COMPOSE="docker compose"; else COMPOSE="docker-compose"; fi
$COMPOSE up -d --wait postgres

export DATABASE_URL="${DATABASE_URL:-postgres://comind:comind@127.0.0.1:54329/comind}"
export PUBLIC_URL="${PUBLIC_URL:-http://localhost:8787}"
export RUST_LOG="${RUST_LOG:-info,sqlx=warn,tower_http=info}"

# Build the client too, so `plugin/scripts/comind` and `claude --plugin-dir ./plugin` use this checkout.
cargo build -p comind
echo "CoMind server starting on $PUBLIC_URL (Ctrl-C to stop)"
exec cargo run -p comind-server
