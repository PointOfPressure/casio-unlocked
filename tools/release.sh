#!/bin/bash
# Publishes the committed installer as Casio Unlocked <version in Cargo.toml>:
#   1. tools/make-dist.sh: both builds, both selftests (Linux + Wine), into dist.release/, then swapped into dist/
#   2. Cloudflare Pages (project casio-unlocked): site/ gets this version's files under /dl/ (versioned names and
#      the stable ones), an index page and latest.json; the whole of site/ is deployed. Pages replaces the site
#      on every deploy, so site/ (gitignored) keeps every version; any listed in the live /dl/VERSIONS but missing
#      here is fetched back first. Then every URL is downloaded and its SHA-256 checked.
#   3. The source at this commit, exported to the public repo (tools/export-public.sh, which refuses payload,
#      app binaries, game data, notes and secrets), committed, tagged vX.Y.Z and pushed.
#   4. A GitHub release vX.Y.Z holding only latest.json (version, and per platform the versioned Pages url,
#      sha256 and size), marked latest. Running apps read it from releases/latest/download/latest.json.
# The binaries never go to GitHub. Needs gh + wrangler logged in, a clean tree and a version not yet released.
#   tools/release.sh ["release notes, one line"]
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH=$HOME/.cargo/bin:$PATH
REPO=PointOfPressure/casio-unlocked
PROJECT=casio-unlocked
SITE_URL=https://$PROJECT.pages.dev
PUB=${CU_PUBLIC_DIR:-$HOME/dev/casio-unlocked-public}
V=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
TAG=v$V
NOTES=${1:-Casio Unlocked $V.}
DATE=$(date -u +%Y-%m-%d)
WIN=casio-unlocked-windows
LIN=casio-unlocked-linux-x86_64
say() { echo "== $*"; }
die() { echo "release.sh: $*" >&2; exit 1; }

[[ $V =~ ^[0-9]+(\.[0-9]+){1,3}$ ]] || die "Cargo.toml version '$V' isn't X.Y.Z"
[ -z "$(git status --porcelain)" ] || die "the tree has uncommitted changes; commit first (the release is HEAD)"
[ -d "$PUB/.git" ] || die "no public repo checkout at $PUB (git clone https://github.com/$REPO $PUB)"
gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1 && die "$TAG is already released"
live=$(curl -fsSL --max-time 20 "https://github.com/$REPO/releases/latest/download/latest.json" 2>/dev/null \
    | python3 -Ic 'import json,sys; print(json.load(sys.stdin)["version"])' 2>/dev/null || true)
if [ -n "$live" ]; then
    [ "$(printf '%s\n%s\n' "$live" "$V" | sort -V | tail -1)" = "$V" ] && [ "$live" != "$V" ] \
        || die "the live release is $live; bump Cargo.toml past it (now $V)"
fi
say "Casio Unlocked $V ($(git rev-parse --short HEAD)), live now: ${live:-none}"

# 1. Build. Hold refresh-installer.sh's lock so it doesn't swap dist/ meanwhile.
LOCK=$HOME/dev/cg100/logs/.installer-refresh.lock
if [ -d "${LOCK%/*}" ]; then exec 9>"$LOCK"; flock -w 900 9 || die "refresh-installer.sh held its lock for 15 minutes"; fi
rm -rf dist.release
tools/make-dist.sh dist.release
B=target/linux-z/release/casio-unlocked
[ "$("$B" version)" = "casio-unlocked $V" ] || die "the Linux build says '$("$B" version)', not $V"
rm -rf dist.old; [ -d dist ] && mv dist dist.old; mv dist.release dist; rm -rf dist.old

# 2. Pages.
mkdir -p site/dl
if curl -fsSL --max-time 20 "$SITE_URL/dl/VERSIONS" -o site/dl/VERSIONS.live 2>/dev/null; then
    while read -r f; do
        [[ $f =~ ^[A-Za-z0-9._-]+$ ]] || continue
        # Taken down on purpose (site/dl/RETIRED, one name per line; copies in ~/dev/casio-unlocked/old-releases).
        [ -f site/dl/RETIRED ] && grep -qxF "$f" site/dl/RETIRED && continue
        [ -f "site/dl/$f" ] || { say "fetching back $f from the live site"; curl -fsSL "$SITE_URL/dl/$f" -o "site/dl/$f"; }
    done < site/dl/VERSIONS.live
fi
rm -f site/dl/VERSIONS.live
cp dist/$WIN.zip "site/dl/$WIN-$V.zip"
cp dist/$LIN.tar.xz "site/dl/$LIN-$V.tar.xz"
cp dist/$WIN.zip dist/$LIN.tar.xz dist/README.txt site/dl/
(cd site/dl && sha256sum "$WIN-$V.zip" "$LIN-$V.tar.xz" > "SHA256SUMS-$V" && sha256sum $WIN.zip $LIN.tar.xz README.txt > SHA256SUMS)
touch site/dl/VERSIONS
{ cat site/dl/VERSIONS; printf '%s\n' "$WIN-$V.zip" "$LIN-$V.tar.xz" "SHA256SUMS-$V"; } | awk '!s[$0]++' > site/dl/VERSIONS.new
mv site/dl/VERSIONS.new site/dl/VERSIONS
python3 -I - "$V" "$DATE" "$NOTES" "$SITE_URL" "$REPO" site <<'PY'
import hashlib, html, json, os, sys
v, date, notes, url, repo, site = sys.argv[1:]
def entry(name):
    p = os.path.join(site, 'dl', name)
    return {"url": f"{url}/dl/{name}", "sha256": hashlib.sha256(open(p, 'rb').read()).hexdigest(), "size": os.path.getsize(p)}
plat = {"windows-x86_64": entry(f"casio-unlocked-windows-{v}.zip"),
        "linux-x86_64": entry(f"casio-unlocked-linux-x86_64-{v}.tar.xz")}
latest = {"version": v, "date": date, "notes": notes, "source": f"https://github.com/{repo}/tree/v{v}", "platforms": plat}
open(os.path.join(site, 'latest.json'), 'w').write(json.dumps(latest, indent=2) + "\n")
w, l = plat["windows-x86_64"], plat["linux-x86_64"]
mb = lambda e: f"{e['size'] / 1e6:.1f} MB"
import shutil, string
src = os.path.join(os.path.dirname(site) or '.', 'tools', 'site-src')
for f in os.listdir(src):
    if not f.endswith('.in'):
        shutil.copy(os.path.join(src, f), os.path.join(site, f))
page = string.Template(open(os.path.join(src, 'index.html.in')).read()).substitute(
    v=html.escape(v), date=html.escape(date), repo=repo, win_mb=mb(w), lin_mb=mb(l), win_sha=w['sha256'], lin_sha=l['sha256'])
open(os.path.join(site, 'index.html'), 'w').write(page)
PY
printf '/latest.json\n  Cache-Control: no-cache\n/dl/casio-unlocked-windows.zip\n  Cache-Control: no-cache\n/dl/casio-unlocked-linux-x86_64.tar.xz\n  Cache-Control: no-cache\n/dl/SHA256SUMS\n  Cache-Control: no-cache\n' > site/_headers
# The app's own parser must accept the latest.json it will read.
got=$("$B" latest site/latest.json) || die "the Linux build refuses site/latest.json"
echo "$got" | grep -q " $V $SITE_URL/dl/$LIN-$V.tar.xz $(sha256sum "site/dl/$LIN-$V.tar.xz" | cut -c1-64) " || die "latest.json reads as: $got"
if command -v wine >/dev/null; then
    gw=$(WINEPREFIX=~/.cache/cu-wine WINEDEBUG=-all wine target/x86_64-pc-windows-gnu/release/casio-unlocked.exe latest site/latest.json 2>/dev/null | tr -d '\r' || true)
    echo "$gw" | grep -q "^windows-x86_64 $V $SITE_URL/dl/$WIN-$V.zip " || die "the exe reads latest.json as: $gw"
fi
say "deploying site/ to Pages ($(find site -type f | wc -l) files)"
out=$(wrangler pages deploy site --project-name "$PROJECT" --branch main --commit-dirty=true --commit-message "Casio Unlocked $V" 2>&1) \
    || { echo "$out" | tail -20 >&2; die "wrangler pages deploy failed"; }
echo "$out" | grep -E 'Success|Deployment complete|pages\.dev' | tail -3
for f in "$WIN-$V.zip" "$LIN-$V.tar.xz" $WIN.zip $LIN.tar.xz README.txt; do
    want=$(sha256sum "site/dl/$f" | cut -c1-64)
    for try in 1 2 3 4 5 6; do
        have=$(curl -fsSL --max-time 120 "$SITE_URL/dl/$f" | sha256sum | cut -c1-64 || true)
        [ "$have" = "$want" ] && break
        sleep 10
    done
    [ "$have" = "$want" ] || die "$SITE_URL/dl/$f serves $have, expected $want"
    say "ok $SITE_URL/dl/$f"
done

# 3. Source.
tools/export-public.sh "$PUB"
git -C "$PUB" add -A
if ! git -C "$PUB" diff --cached --quiet; then
    git -C "$PUB" -c user.name=PointOfPressure -c user.email=191872611+PointOfPressure@users.noreply.github.com \
        commit -q -m "Casio Unlocked $V"
fi
git -C "$PUB" -c user.name=PointOfPressure -c user.email=191872611+PointOfPressure@users.noreply.github.com \
    tag -a "$TAG" -m "Casio Unlocked $V" 2>/dev/null || [ "$(git -C "$PUB" rev-parse "$TAG^{commit}")" = "$(git -C "$PUB" rev-parse HEAD)" ] || die "tag $TAG exists on another commit"
git -C "$PUB" push -q origin HEAD:main "$TAG"

# 4. The release: latest.json only.
gh release create "$TAG" site/latest.json --repo "$REPO" --verify-tag --latest --title "Casio Unlocked $V" \
    --notes "$NOTES

Downloads: $SITE_URL/ (the builds are not on GitHub; this release holds only latest.json, which the app reads to offer updates)."
for try in 1 2 3 4 5 6; do
    curl -fsSL --max-time 20 "https://github.com/$REPO/releases/latest/download/latest.json" | cmp -s - site/latest.json && break
    sleep 10
done
curl -fsSL --max-time 20 "https://github.com/$REPO/releases/latest/download/latest.json" | cmp -s - site/latest.json \
    || die "releases/latest/download/latest.json isn't the new one yet"
say "released $V: $SITE_URL/  https://github.com/$REPO/releases/tag/$TAG"
cat site/dl/SHA256SUMS-"$V"
