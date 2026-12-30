#!/bin/bash
# Exports the installer's SOURCE (as committed at HEAD) into the public repo checkout $1, replacing what's
# there (its .git is kept). Only the allowlist below goes in, plus tools/public/* at the top. Then it refuses
# (exit 1, and prints why) if anything that must never be public is in the export:
#   payload/ (CASIO OS images, os-pair.bin.zst, CGOS.info), app binaries (.g3a, .bin, .zst, .exe), game data
#   (.WAD, BADAPPLE), ref/, internal notes (BRIEF, HANDOFF, REPORT, NOW), dist/, logs, any webhook URL,
#   token or key, the log webhook itself, or this machine's git e-mail.
#   tools/export-public.sh DEST [--list]     --list: print every exported file with its size
set -euo pipefail
cd "$(dirname "$0")/.."
DEST=${1:?usage: tools/export-public.sh DEST [--list]}
[ -z "$(git status --porcelain -- src Cargo.toml Cargo.lock build.rs assets packaging vendor tools functions)" ] \
    || { echo "uncommitted source changes: commit first (the export is HEAD)" >&2; exit 1; }
ALLOW=(src Cargo.toml Cargo.lock build.rs assets packaging vendor functions
       tools/make-dist.sh tools/test-x11-close.sh tools/pack-payload.sh tools/mkpatch.py tools/make-storage-patch.py docs/REVERSE-ENGINEERING.md docs/ERASE-AND-RESTORE-875.md tools/release.sh tools/site-page.py tools/release-cgplus.sh tools/cgplus-list.py tools/export-public.sh tools/stub-payload.py tools/drive-test.py tools/fake-calc.py)
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
git archive HEAD -- "${ALLOW[@]}" | tar -x -C "$T"
cp tools/public/README.md tools/public/LICENSE tools/public/COPYING tools/public/AGENTS.md tools/public/CLAUDE.md "$T/"
mkdir -p "$T/.github" && cp -r tools/public/github/. "$T/.github/"
cp tools/public/gitignore "$T/.gitignore"

bad=0
no() { echo "REFUSED: $*" >&2; bad=1; }
while IFS= read -r f; do
    case "$f" in
        .github/workflows/ci.yml|.github/pull_request_template.md) ;;
        payload/*|ref/*|dist/*|dist.*/*|site/*|target/*|phase2/*|.github/*) no "$f (folder that stays private)";;
    esac
    case "${f##*/}" in
        *.zst|*.g3a|*.G3A|*.bin|*.BIN|*.wad|*.WAD|*.exe|*.dll|*.so|*.log|*.info|SHA256SUMS|SIZES) no "$f (binary, payload or log)";;
        *BRIEF*|*HANDOFF*|*REPORT*|NOW*|*helper*.md|*announce*|start*.sh|hw-test*) no "$f (internal notes or tools)";;
        *BADAPPLE*|*DOOM1*|*CGOS*) no "$f (app or game data)";;
    esac
done < <(cd "$T" && find . -type f | sed 's|^\./||' | sort)
# Secrets: webhook URLs, tokens, keys, this machine's log hook and git e-mail.
pat='discord(app)?\.com/api/webhooks/[0-9]|hooks\.slack\.com/services|gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{20,}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY|xox[abprs]-[0-9A-Za-z-]{10,}|sk-[A-Za-z0-9_-]{30,}|CLOUDFLARE_API_TOKEN=[^ $]'
# (this script holds the patterns themselves; the private-value checks below still cover it)
if hits=$(grep -rnIE --exclude=export-public.sh "$pat" "$T"); then no "secret-looking text:"; echo "$hits" | sed "s|$T/||" | cut -c1-160 >&2; fi
for s in "$(head -1 "$HOME/.config/casio-unlocked/log-hook" 2>/dev/null)" "$(git config user.email)" "$HOME"; do
    case "$s" in *users.noreply.github.com) continue;; esac
    [ ${#s} -ge 6 ] || continue
    if grep -rlF -- "$s" "$T" >/dev/null; then no "a private value (log hook, git e-mail or home path) is in: $(grep -rlF -- "$s" "$T" | sed "s|$T/||" | tr '\n' ' ')"; fi
done
big=$(cd "$T" && find . -type f -size +5M | sed 's|^\./||')
[ -z "$big" ] || no "files over 5 MB: $big"
[ $bad = 0 ] || { echo "export refused, $DEST untouched" >&2; exit 1; }

if [ "${2:-}" = --list ]; then (cd "$T" && find . -type f -printf '%10s  %P\n' | sort -k2); fi
mkdir -p "$DEST"
rsync -a --delete --exclude=/.git "$T/" "$DEST/"
echo "exported $(cd "$T" && find . -type f | wc -l) files from $(git rev-parse --short HEAD) to $DEST, checks passed"
