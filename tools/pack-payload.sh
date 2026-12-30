#!/bin/bash
# Rebuilds payload/*.zst from ref/. The app embeds these and checks payload/SHA256SUMS after unpacking.
#   tools/pack-payload.sh            everything
#   tools/pack-payload.sh CGOS.g3a   only CG100+ (ref/apps/CGOS.g3a): its .zst, its SHA256SUMS and SIZES
#                                    lines (in place), payload/CGOS.info and payload/cgplus.json. For a CG100+ of
#                                    one file only. Same bytes as a full run.
#   tools/pack-payload.sh cgplus BUILD DATE NEWS...
#                                    CG100+ in parts: BUILD is a cg100-addins build folder (parts.json, CGOS.g3a, the
#                                    CG*.CGP or .CG*.CGP). Replaces every CG100+ file in payload/ and writes built-in.json; the
#                                    files are kept in ref/apps/ for full runs.
#   tools/pack-payload.sh notes FOLDER
#                                    the notes for eActivity: FOLDER is what cg100-plus' cgos/tools/allnotes.py wrote.
#                                    Kept in ref/notes/ for full runs. Needs an eActivity of 29 Dec 2026 or later.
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
# One file more or another one in its place: its .zst, and its lines in SHA256SUMS and SIZES. (no sed -i or stat: a Mac's differ)
put_one() { # name, from payload/NAME.raw
    zstd -q -19 --long=24 -f "payload/$1.raw" -o "payload/$1.zst"
    for t in SHA256SUMS SIZES; do
        grep -vF "  $1" "payload/$t" > "payload/$t.new" || true
        mv "payload/$t.new" "payload/$t"
    done
    echo "$(sha256sum "payload/$1.raw" | cut -d' ' -f1)  $1" >> payload/SHA256SUMS
    echo "$(($(wc -c < "payload/$1.raw")))  $1" >> payload/SIZES
    rm -f "payload/$1.raw"
}
# CG100+'s files in payload/, with or without the dot in front of a part's name. ([.]CGEACT.CGP is eActivity's.)
drop_cgplus() {
    find payload \( -name 'CGOS*.g3a.zst' -o -name 'CG*.CGP.zst' -o -name '.CG*.CGP.zst' \) ! -name CGEACT.CGP.zst ! -name .CGEACT.CGP.zst -delete
}
if [ "${1:-}" = cgplus ]; then
    B=${2:?a build folder}; shift 2
    tools/cgplus-list.py embed "$B" "$@"    # checks every file against parts.json
    mkdir -p "$R/apps"
    drop_cgplus
    for t in SHA256SUMS SIZES; do      # (no sed -i or stat: they differ on a Mac)
        grep -vE '  (CGOS.*\.g3a|\.?CG.*\.CGP)$' "payload/$t" > "payload/$t.new" || true
        grep -E '  \.?CGEACT\.CGP$' "payload/$t" >> "payload/$t.new" || true
        mv "payload/$t.new" "payload/$t"
    done
    for f in $(tools/cgplus-list.py from); do
        cp "$B/$f" "$R/apps/$f"
        pack "apps/$f" "$f"
        echo "$(sha256sum "payload/$f.raw" | cut -d' ' -f1)  $f" >> payload/SHA256SUMS
        echo "$(($(wc -c < "payload/$f.raw")))  $f" >> payload/SIZES
        rm -f "payload/$f.raw"
    done
    python3 -Ic 'import json,sys; print(json.load(open(sys.argv[1]))["build"], sys.argv[2])' "$B/parts.json" "$1" | tee "$R/apps/BUILD" > payload/CGOS.info
    tools/cgplus-list.py built-in
    exit 0
elif [ "${1:-}" = notes ]; then
    F=${2:?the folder allnotes.py wrote}
    python3 -I tools/pack-notes.py "$F" payload/NOTES.BIN.raw
    if [ ! "$F" -ef "$R/notes" ]; then rm -rf "$R/notes"; mkdir -p "$R"; cp -R "$F" "$R/notes"; fi
    put_one NOTES.BIN
    exit 0
elif [ "${1:-}" = CGOS.g3a ]; then
    # A core with a set id belongs to parts of the same build: alone it would be a CG100+ with none of them.
    if grep -aq 'CGSET:[0-9a-f]\{8\}' "$R/apps/CGOS.g3a" || tools/cgplus-list.py from | grep -q 'CGP$'; then
        echo "this CG100+ comes in parts: tools/pack-payload.sh cgplus BUILD DATE NEWS..." >&2; exit 1
    fi
    pack apps/CGOS.g3a CGOS.g3a
    sum=$(sha256sum payload/CGOS.g3a.raw | cut -d' ' -f1)
    size=$(stat -c %s payload/CGOS.g3a.raw)
    sed -i "s|^[0-9a-f]\{64\}  CGOS.g3a$|$sum  CGOS.g3a|" payload/SHA256SUMS
    sed -i "s|^[0-9]\+  CGOS.g3a$|$size  CGOS.g3a|" payload/SIZES
    rm -f payload/CGOS.g3a.raw
    grep -qx "$sum  CGOS.g3a" payload/SHA256SUMS && grep -qx "$size  CGOS.g3a" payload/SIZES
    cgos_info
    tools/cgplus-list.py built-in
    exit 0
elif [ -n "${1:-}" ]; then
    echo "usage: tools/pack-payload.sh [CGOS.g3a | cgplus BUILD DATE NEWS... | notes FOLDER]" >&2; exit 2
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
# CG100+: the files packaging/cgplus/built-in.json names. In 1.0.x that is CGOS.g3a and CGOS-giac.g3a (cg100-addins
# tools/build-giac.sh: ~4.7 MB, runs from flash, so it only goes on a 15 MB storage, as CGOS.g3a).
drop_cgplus
for f in $(tools/cgplus-list.py from); do pack "apps/$f" "$f"; done
pack apps/CGDoom.g3a                   CGDoom.g3a
pack apps/DOOM1.WAD                    DOOM1.WAD
pack apps/BadApple.g3a                 BadApple.g3a
pack apps/BADAPPLE.BIN                 BADAPPLE.BIN
# Emulators ported by xamero (ref/apps/xamero/SOURCES: upstream, Discord message, SHA-256). MIT.
pack apps/xamero/NESizm.g3a            NESizm.g3a
# Prizoop as it came only starts on 02.20; the fixed copy starts on 02.00 too.
python3 -I tools/fix-prizoop.py "$R/apps/xamero/Prizoop.g3a" payload/Prizoop.g3a.raw
zstd -q -19 --long=24 -f payload/Prizoop.g3a.raw -o payload/Prizoop.g3a.zst
# Abyss by TanksForDying (ref/apps/tanks/SOURCES). g3a GPL-2.0-or-later, ABYSS.DAT CC BY-SA 4.0.
pack apps/tanks/Abyss.g3a              Abyss.g3a
pack apps/tanks/ABYSS.DAT              ABYSS.DAT
# Pips, our dice roguelike (ref/apps/pips/SOURCES: ~/dev/pips commit and SHA-256).
pack apps/pips/Pips.g3a                Pips.g3a
# Beta ports from ~/dev/cg100-ports (ref/apps/beta/SOURCES has each one's commit and SHA-256).
for f in Duet.g3a Maverick.g3a MOMENTO.g3a DCGE.g3a; do pack apps/beta/$f $f; done
pack apps/beta/ProtoMine.g3a ProtoMin.g3a  # 8.3 name on the drive
# eActivity (cg100-plus, ./build.sh eactivity): the add-in and its part, of one build and of the same source as CG100+.
# The part is .CGEACT.CGP, or CGEACT.CGP in a build from before 29 Dec 2026; build.rs takes the one that is there.
E=.CGEACT.CGP; [ -f "$R/apps/eactivity/$E" ] || E=CGEACT.CGP
rm -f payload/CGEACT.CGP.zst payload/.CGEACT.CGP.zst
for f in EACT.g3a $E; do pack apps/eactivity/$f $f; done
[ "$(grep -ao 'CGSET:[0-9a-f]\{8\}' "$R/apps/eactivity/EACT.g3a")" = "CGSET:$(head -c 24 "$R/apps/eactivity/$E" | tail -c 8)" ] \
    || { echo "EACT.g3a and $E aren't of one build" >&2; exit 1; }
# The notes for eActivity (cg100-plus, python3 cgos/tools/allnotes.py ref/notes), all in one file: src/notes.rs.
python3 -I tools/pack-notes.py "$R/notes" payload/NOTES.BIN.raw
zstd -q -19 --long=24 -f payload/NOTES.BIN.raw -o payload/NOTES.BIN.zst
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
# Model 875 on CASIO's 02.10 or 02.20 (payload.rs DERIVED; FL74): the 876's 02.20 images with the model ID at 0xB5FE80 set
# to 875. That spot is outside CASIO's checksum, and the calc's own ID goes over it before a write.
printf 'CUP1\x00\xb5\xfe\x80\x00\x00\x00\x06875\x00\x00U' > payload/os-2.20-cu-875.bin.patch.raw
zstd -q -19 -f payload/os-2.20-cu-875.bin.patch.raw -o payload/os-2.20-cu-875.bin.patch.zst
for f in cu/os-2.20-cu-876.bin:os-2.20-cu-875.bin os-0212/os-2.20-stock-876.bin:os-2.20-stock-875.bin \
    cu/os-2.20-cu-876-storage.bin:os-2.20-cu-875-storage.bin; do
    { head -c $((0xB5FE80)) "$R/${f%%:*}"; printf '875\x00\x00U'; tail -c +$((0xB5FE87)) "$R/${f%%:*}"; } \
        | sha256sum | sed "s|  .*|  ${f#*:}|" > "payload/${f#*:}.sum"
done
# (dotglob: *.raw has to match .CGMATHS.CGP.raw too.)
(cd payload && shopt -s dotglob && { sha256sum *.raw | sed 's/\.raw$//'; cat *.sum; } > SHA256SUMS \
    && { for f in *.raw; do echo "$(stat -c %s "$f")  ${f%.raw}"; done; cat *.size; } > SIZES && rm -f *.raw *.sum *.size)
cgos_info
tools/cgplus-list.py built-in
ls -la payload
