#!/bin/sh
# tools/stub-payload.sh: empty payload/ files so the source compiles without CASIO's OS images and the apps
# (CI, code checks, contributors). An app built with it can't flash or copy anything: every file fails its
# SHA-256 check. For a real build, use tools/pack-payload.sh (README.md).
set -e
cd "$(dirname "$0")/.."
[ -e payload/SHA256SUMS ] && { echo "payload/ is already there"; exit 0; }
mkdir -p payload
for n in $(grep -o 'zst!("[^"]*")' src/payload.rs | cut -d'"' -f2); do : > "payload/$n.zst"; done
: > payload/SHA256SUMS; : > payload/SIZES; : > payload/CGOS.info
echo "stub payload/ written: builds, but can't flash"
