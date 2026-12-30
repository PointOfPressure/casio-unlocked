#!/bin/bash
# Builds both binaries, runs the selftest on each, and fills dist/ (or the folder given as $1): the Linux
# tar.xz, the Windows zip, README.txt and SHA256SUMS. Each download stays under Discord's 10 MB upload cap
# (checked at the end). ~/dev/cg100/refresh-installer.sh builds into a fresh folder and swaps it in.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${1:-dist}
export PATH=$HOME/.cargo/bin:$PATH
# Where the app sends its log (src/log.rs): the relay on the Pages site (functions/api/log.js), which holds
# the Discord webhook as a secret. Release builds only; a plain cargo build sends nothing.
export CU_LOG_HOOK=https://casio-unlocked.pages.dev/api/log
# Both builds at once (separate target folders): fat LTO keeps one core busy for minutes each.
# Linux at opt-level z: its GUI stack is larger (tar.xz at opt 3: 10.9 MB, at s: 9.94 MB, at z: 9.64 MB,
# all with the 0.3 payload). panic=abort would save 0.38 MB more, but then a panic in the copy thread
# would close the window mid-copy instead of ending that thread.
CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_TARGET_DIR=target/linux-z cargo build --release -q &
LPID=$!
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc cargo build --release -q --target x86_64-pc-windows-gnu
if [[ "$(uname -s)" == Darwin ]]; then
    CARGO_TARGET_DIR=target/macos cargo build --release -q &
    MPID=$!
fi
wait $LPID
if [[ "$(uname -s)" == Darwin ]]; then wait $MPID; fi
LIN=target/linux-z/release/casio-unlocked
WIN=target/x86_64-pc-windows-gnu/release/casio-unlocked.exe
MAC=
ARCH=$(uname -m)
if [[ "$(uname -s)" == Darwin ]]; then
    MAC=target/macos/release/casio-unlocked
    MST=$("$MAC" selftest)
    echo "$MST" | tail -1 | grep -q PASSED || { echo "$MST" | grep FAIL >&2; echo "macOS selftest FAILED" >&2; exit 1; }
    echo "selftest macOS: $(echo "$MST" | grep -c ' ok ') checks PASSED"
fi
LST=$("$LIN" selftest)
echo "$LST" | tail -1 | grep -q PASSED || { echo "$LST" | grep FAIL >&2; echo "Linux selftest FAILED" >&2; exit 1; }
echo "selftest linux: $(echo "$LST" | grep -c ' ok ') checks PASSED"
# Closing the window from its title bar (skipped, exit 77, where Xvfb and a window manager are missing).
tools/test-x11-close.sh "$LIN" || [ $? = 77 ] || exit 1
# Moved, minimised, light to dark, the file dialog, files dropped, text pasted (77 as above).
tools/test-x11-use.py "$LIN" || [ $? = 77 ] || exit 1
if command -v wine >/dev/null; then
    WST=$(WINEPREFIX=~/.cache/cu-wine WINEDEBUG=-all wine "$WIN" selftest 2>/dev/null | tr -d '\r')
    echo "$WST" | tail -1 | grep -q PASSED || { echo "$WST" | grep FAIL >&2; echo "Windows selftest (Wine) FAILED" >&2; exit 1; }
    echo "selftest exe under wine: $(echo "$WST" | grep -c ' ok ') checks PASSED"
fi
rm -rf "$OUT" && mkdir -p "$OUT/casio-unlocked-linux-x86_64"
cp "$LIN" packaging/dist/README.txt "$OUT/casio-unlocked-linux-x86_64/"
XZ_OPT="--x86 --lzma2=preset=9e,dict=32MiB" tar -C "$OUT" --owner=0 --group=0 -cJf "$OUT/casio-unlocked-linux-x86_64.tar.xz" casio-unlocked-linux-x86_64
rm -rf "$OUT/casio-unlocked-linux-x86_64"
cp packaging/dist/README.txt "$OUT/README.txt"
cp "$WIN" "$OUT/casio-unlocked.exe"
(cd "$OUT" && zip -9 -q -X casio-unlocked-windows.zip casio-unlocked.exe README.txt && rm casio-unlocked.exe)
if [[ -n "$MAC" ]]; then
    mkdir -p "$OUT/casio-unlocked-macos-$ARCH"
    cp "$MAC" "$OUT/casio-unlocked-macos-$ARCH/casio-unlocked"
    cp packaging/dist/README.txt "$OUT/casio-unlocked-macos-$ARCH/README.txt"
    (cd "$OUT" && zip -9 -q -X casio-unlocked-macos-$ARCH.zip casio-unlocked-macos-$ARCH/casio-unlocked casio-unlocked-macos-$ARCH/README.txt)
    rm -rf "$OUT/casio-unlocked-macos-$ARCH"
fi
(cd "$OUT" && sha256sum casio-unlocked-linux-x86_64.tar.xz casio-unlocked-windows.zip README.txt > SHA256SUMS)
if [[ -n "$MAC" ]] && command -v sha256sum >/dev/null; then
    (cd "$OUT" && sha256sum casio-unlocked-macos-$ARCH.zip >> SHA256SUMS)
fi
# The Windows zip goes on the jailbreak card as a file, so it must fit. The Linux tar.xz passed 10 MB with the
# emulators (0.5.6): the card links it to the Pages site instead.
# 0.5.7 (Abyss and its 1.4 MB word file) took the Windows zip past 10 MB too: the card links both.
for f in "$OUT"/*.tar.xz "$OUT"/*.zip; do
    [ "$(stat -c %s "$f")" -lt 10000000 ] || echo "note: $f is over 10 MB: link it, don't attach it" >&2
done
ls -la "$OUT"; cat "$OUT/SHA256SUMS"
