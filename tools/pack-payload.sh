#!/bin/bash
# Rebuilds payload/*.zst from ref/. The app embeds these and checks payload/SHA256SUMS after unpacking.
#   tools/pack-payload.sh            everything
#   tools/pack-payload.sh CGOS.g3a   only CG100+ (ref/apps/CGOS.g3a): its .zst, its SHA256SUMS and SIZES
#                                    lines (in place) and payload/CGOS.info. Same bytes as a full run.
set -euo pipefail
cd "$(dirname "$0")/.."
R=ref
pack() { # src name
    cp "$R/$1" "payload/$2.raw"
    zstd -q -19 --long=24 -f "payload/$2.raw" -o "payload/$2.zst"
}
# Which CG100+ is inside, for the Update CG100+ screen: "<commit> <YYYY-MM-DD>". ref/apps/BUILD holds the
# cg100-addins commit (and its date, when refresh-installer.sh wrote it); else the file's own date.
cgos_info() {
    read -r h d _ < "$R/apps/BUILD" || true
    echo "${h:-unknown} ${d:-$(date -u -r "$R/apps/CGOS.g3a" +%Y-%m-%d)}" > payload/CGOS.info
}
if [ "${1:-}" = CGOS.g3a ]; then
    pack apps/CGOS.g3a CGOS.g3a
    sum=$(sha256sum payload/CGOS.g3a.raw | cut -d' ' -f1)
    size=$(stat -c %s payload/CGOS.g3a.raw)
    sed -i "s|^[0-9a-f]\{64\}  CGOS.g3a$|$sum  CGOS.g3a|" payload/SHA256SUMS
    sed -i "s|^[0-9]\+  CGOS.g3a$|$size  CGOS.g3a|" payload/SIZES
    rm -f payload/CGOS.g3a.raw
    grep -qx "$sum  CGOS.g3a" payload/SHA256SUMS && grep -qx "$size  CGOS.g3a" payload/SIZES
    cgos_info
    exit 0
elif [ -n "${1:-}" ]; then
    echo "usage: tools/pack-payload.sh [CGOS.g3a]" >&2; exit 2
fi
rm -f payload/os-2.20-cu-876.bin.zst payload/os-2.00-cu-875.bin.zst
pack restore/flasher-bfd.bin          flasher-bfd.bin
# Both OS images go in one stream (876 then 875): they share most bytes, so the pair packs to 4.8 MB
# instead of 8.7 MB. The app cuts each image back out (payload.rs SLICES) and checks its own SHA-256.
cat "$R/cu/os-2.20-cu-876.bin" "$R/cu/os-2.00-cu-875.bin" > payload/os-pair.bin.raw
zstd -q --ultra -22 --long=25 -f payload/os-pair.bin.raw -o payload/os-pair.bin.zst
for f in os-2.20-cu-876.bin:cu/os-2.20-cu-876.bin os-2.00-cu-875.bin:cu/os-2.00-cu-875.bin; do
    sha256sum "$R/${f#*:}" | sed "s|  .*|  ${f%%:*}|" > "payload/${f%%:*}.sum"
    echo "$(stat -c %s "$R/${f#*:}")  ${f%%:*}" > "payload/${f%%:*}.size"
done
# Our own loader and hook (~/dev/cu-loader, tests/run-all.sh). mpm.bin is the file name the hook loads.
pack cu/mpm.bin                        menu-876.bin
pack cu/mpm.bin                        menu-875.bin
pack apps/CGOS.g3a                     CGOS.g3a
pack apps/CGDoom.g3a                   CGDoom.g3a
pack apps/DOOM1.WAD                    DOOM1.WAD
pack apps/BadApple.g3a                 BadApple.g3a
pack apps/BADAPPLE.BIN                 BADAPPLE.BIN
# Emulators ported by xamero (ref/apps/xamero/SOURCES: upstream, Discord message, SHA-256). MIT.
pack apps/xamero/NESizm.g3a            NESizm.g3a
pack apps/xamero/Prizoop.g3a           Prizoop.g3a
# Abyss by TanksForDying (ref/apps/tanks/SOURCES). g3a GPL-2.0-or-later, ABYSS.DAT CC BY-SA 4.0.
pack apps/tanks/Abyss.g3a              Abyss.g3a
pack apps/tanks/ABYSS.DAT              ABYSS.DAT
# Pips, our dice roguelike (ref/apps/pips/SOURCES: ~/dev/pips commit and SHA-256).
pack apps/pips/Pips.g3a                Pips.g3a
# Beta ports from ~/dev/cg100-ports (ref/apps/beta/SOURCES has each one's commit and SHA-256).
for f in Duet.g3a Maverick.g3a MOMENTO.g3a DCGE.g3a; do pack apps/beta/$f $f; done
pack apps/beta/ProtoMine.g3a ProtoMin.g3a  # 8.3 name on the drive
# Stock OS for Restore: CASIO's image with the model ID set, stored as the bytes that undo our hook.
# tools/prove-stock.sh shows both stock files equal what CASIO's own updaters write.
patch() { # jailbreak-image stock-image name
    python3 -I tools/mkpatch.py "$R/$1" "$R/$2" "payload/$3.patch.raw"
    zstd -q -19 -f "payload/$3.patch.raw" -o "payload/$3.patch.zst"
    sha256sum "$R/$2" | sed "s|  .*|  $3|" > "payload/$3.sum"
}
patch cu/os-2.20-cu-876.bin os-0212/os-2.20-stock-876.bin os-2.20-stock-876.bin
patch cu/os-2.00-cu-875.bin os-0212/friends-0202/os-2.00-stock-875.bin os-2.00-stock-875.bin
# The storage unlock (15 MB, 142 blocks with 119 of them files): the same jailbreak image, patched.
python3 -I tools/make-storage-patch.py "$R/cu/os-2.20-cu-876.bin" "$R/cu/os-2.20-cu-876-storage.bin" 142 119
patch cu/os-2.20-cu-876.bin cu/os-2.20-cu-876-storage.bin os-2.20-cu-876-storage.bin
# Model 875 already on CASIO's 02.20 (payload.rs DERIVED): the 876 kit's 02.20 images with the model ID at
# 0xB5FE80 set to 875. That spot is outside CASIO's checksum, and the calc's own ID goes over it before a write.
printf 'CUP1\x00\xb5\xfe\x80\x00\x00\x00\x06875\x00\x00U' > payload/os-2.20-cu-875.bin.patch.raw
zstd -q -19 -f payload/os-2.20-cu-875.bin.patch.raw -o payload/os-2.20-cu-875.bin.patch.zst
for f in cu/os-2.20-cu-876.bin:os-2.20-cu-875.bin os-0212/os-2.20-stock-876.bin:os-2.20-stock-875.bin; do
    { head -c $((0xB5FE80)) "$R/${f%%:*}"; printf '875\x00\x00U'; tail -c +$((0xB5FE87)) "$R/${f%%:*}"; } \
        | sha256sum | sed "s|  .*|  ${f#*:}|" > "payload/${f#*:}.sum"
done
(cd payload && { sha256sum *.raw | sed 's/\.raw$//'; cat *.sum; } > SHA256SUMS \
    && { for f in *.raw; do echo "$(stat -c %s "$f")  ${f%.raw}"; done; cat *.size; } > SIZES && rm -f *.raw *.sum *.size)
cgos_info
ls -la payload
