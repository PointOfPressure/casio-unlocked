#!/bin/bash
# On a Mac: takes the app out of its zip as a person gets it, and looks whether it is whole and its window stays open.
#   tools/try-app.sh ZIP
set -euo pipefail
Z=${1:?the zip of tools/make-app.sh}
T=$(mktemp -d); trap 'pkill -f "$T/" || true; rm -rf "$T"' EXIT
ditto -x -k "$Z" "$T"
A="$T/Casio Unlocked.app"; B="$A/Contents/MacOS/casio-unlocked"
codesign --verify --strict --verbose "$A"
lipo -archs "$B"; "$B" version
[ -s "$A/Contents/Resources/icon.icns" ]
open "$A"
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
    sleep 1; pgrep -f "$B" >/dev/null || { echo "the app has closed by itself" >&2; tail -20 ~/Library/Logs/casio-unlocked.log ~/Library/Logs/*/casio-unlocked.log 2>/dev/null; exit 1; }
done
echo "open for 15 s"
