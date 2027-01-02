#!/usr/bin/env bash
# `magic tunnel setup` with a real certificate from Pebble, Let's Encrypt's test server:
#   go install github.com/letsencrypt/pebble/v2/cmd/{pebble,pebble-challtestsrv}@v2.10.3
#   bash crates/magic/tests/tunnel/setup.sh <folder with both programs> <Pebble's source>
set -euo pipefail
bin=$1 src=$2 tmp=$(mktemp -d)
trap 'kill $(jobs -p) 2>/dev/null || true; rm -rf "$tmp"' EXIT
"$bin/pebble-challtestsrv" -dnsserver 127.0.0.1:8053 -management 127.0.0.1:8055 \
  -http01 "" -https01 "" -tlsalpn01 "" -doh "" -defaultIPv6 "" >"$tmp/dns.log" 2>&1 &
(cd "$src" && PEBBLE_VA_NOSLEEP=1 exec "$bin/pebble" -config test/config/pebble-config.json \
  -dnsserver 127.0.0.1:8053) >"$tmp/pebble.log" 2>&1 &
for _ in $(seq 50); do curl -sko /dev/null https://localhost:14000/dir && break; sleep 0.1; done
PEBBLE_URL=https://localhost:14000/dir PEBBLE_CA="$src/test/certs/pebble.minica.pem" \
  CHALLTESTSRV=http://127.0.0.1:8055 \
  cargo test -p magic --test it tunnel_setup_gives || { tail -20 "$tmp/pebble.log"; exit 1; }
