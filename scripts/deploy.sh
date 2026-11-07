#!/usr/bin/env bash
# Deploy the port BESIDE the Go service. 8009/8019 (the production tunnel) are
# not touched; this script owns 8030 (app) and 8031 (nginx).
set -euo pipefail

HOST="${HOST:-thinkcentre}"
SRC="$(cd "$(dirname "$0")/.." && pwd)"
REMOTE=/home/alvaro/kindred-rs-build
WEB=/home/alvaro/kindred-rs-web

if [ -n "$(git -C "$SRC" status --porcelain 2>/dev/null)" ]; then
  echo "deploy: tree is dirty; commit before deploying (provenance)" >&2
  exit 1
fi

echo "== web build =="
if [ ! -f "$SRC/web/dist/index.html" ]; then
  (cd "$SRC/web" && pnpm install --reporter=silent && pnpm build)
fi
[ -f "$SRC/web/dist/index.html" ] || { echo "deploy: web/dist missing" >&2; exit 1; }

echo "== sync =="
rsync -a --delete --exclude target --exclude node_modules --exclude .git \
  "$SRC/" "$HOST:$REMOTE/"

echo "== build on the host (TMPDIR under /) =="
ssh "$HOST" "mkdir -p /home/alvaro/build-tmp && cd $REMOTE && \
  TMPDIR=/home/alvaro/build-tmp cargo build --release --offline"

echo "== install =="
ssh "$HOST" "sudo install -m755 $REMOTE/target/release/kindred-rs /usr/local/bin/kindred-rs.new && \
  sudo mv /usr/local/bin/kindred-rs.new /usr/local/bin/kindred-rs && \
  rm -rf $WEB && mkdir -p $WEB && cp -a $REMOTE/web/dist/. $WEB/"

ssh "$HOST" "sudo install -m644 $REMOTE/deploy/kindred-rs.service /etc/systemd/system/kindred-rs.service && \
  sudo systemctl daemon-reload && sudo systemctl enable kindred-rs >/dev/null 2>&1 || true"

if ssh "$HOST" "test -f /etc/nginx/sites-available/kindling-rs"; then
  echo "== nginx config already present =="
else
  ssh "$HOST" "sudo cp $REMOTE/deploy/nginx-kindling-rs.conf /etc/nginx/sites-available/kindling-rs && \
    sudo ln -sf /etc/nginx/sites-available/kindling-rs /etc/nginx/sites-enabled/kindling-rs && \
    sudo nginx -t && sudo systemctl reload nginx"
fi

echo "== restart =="
ssh "$HOST" "sudo systemctl restart kindred-rs"

echo "== wait for readiness =="
for i in $(seq 1 60); do
  if ssh "$HOST" "curl -fsS --max-time 3 http://127.0.0.1:8030/api/v1/health" 2>/dev/null | grep -q '"index_loaded":true'; then
    echo "ready after ${i}s"
    break
  fi
  sleep 2
done

echo "== gate =="
"$SRC/scripts/gate.sh" "http://127.0.0.1:8031"
