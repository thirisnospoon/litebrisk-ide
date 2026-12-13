#!/bin/sh
# The in-app update end to end on Linux (LITEBRISK_IDE_SMOKE_UPDATE, docs/testing.md): an
# unpacked package with the smoke build as its program updates itself from a signed
# 9.9.9 `.tar.gz` served by a local feed (file:// URLs), with a throwaway key.
#
# Usage (from the repository root, after
#   cargo build --profile smoke -p litebrisk-ide --features smoke):
#   scripts/smoke-update-linux.sh [1|balloon|dialog|ready]
# Needs xvfb-run. Prints PASS or FAIL; the log is $OUT/UPDATE.log.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
EXE="$ROOT/target/smoke/litebrisk-ide"
OUT=${OUT:-/tmp/litebrisk-smokes}
LIMIT=${LIMIT:-120}
VALUE=${1:-1}
[ -x "$EXE" ] || { echo "build the smoke exe first: $EXE is missing" >&2; exit 2; }
mkdir -p "$OUT"
work=$(mktemp -d "${TMPDIR:-/tmp}/litebrisk-update-XXXXXX")
trap 'rm -rf "$work"' EXIT

# The signing tool, built once.
cargo build -q -p update --example update-sign --manifest-path "$ROOT/Cargo.toml"
sign="$ROOT/target/debug/examples/update-sign"
"$sign" keygen "$work/test.key" >/dev/null
pub=$("$sign" pubkey "$work/test.key")

# The installed copy: what a package unpacks to, with the smoke build as its program.
inst="$work/install"
mkdir -p "$inst/lib"
cp "$EXE" "$inst/litebrisk-ide"
cp "$ROOT/LICENSE-MIT" "$inst/THIRD-PARTY-NOTICES.txt"
echo old > "$inst/lib/marker.txt"

# The new release: the same files and UPDATED.txt, as litebrisk-ide-9.9.9-linux-x64.tar.gz.
top=litebrisk-ide-9.9.9-linux-x64
mkdir -p "$work/new/$top/lib"
cp "$EXE" "$work/new/$top/litebrisk-ide"
cp "$ROOT/LICENSE-MIT" "$work/new/$top/THIRD-PARTY-NOTICES.txt"
echo new > "$work/new/$top/lib/marker.txt"
echo "updated to 9.9.9" > "$work/new/$top/UPDATED.txt"
tar --owner=0 --group=0 --numeric-owner -czf "$work/$top.tar.gz" -C "$work/new" "$top"
"$sign" sign "$work/test.key" "$work/$top.tar.gz" 9.9.9 >/dev/null

size=$(stat -c %s "$work/$top.tar.gz")
hash=$(sha256sum "$work/$top.tar.gz" | cut -d' ' -f1)
cat > "$work/feed.json" <<EOF
{
  "tag_name": "v9.9.9",
  "name": "Litebrisk IDE 9.9.9",
  "published_at": "2030-01-01T00:00:00Z",
  "html_url": "https://github.com/thirisnospoon/litebrisk-ide/releases/tag/v9.9.9",
  "body": "## What's new\n\n- The smoke's release.\n",
  "assets": [
    {"name": "$top.tar.gz", "size": $size, "digest": "sha256:$hash", "browser_download_url": "file://$work/$top.tar.gz"},
    {"name": "$top.tar.gz.sig.json", "size": 0, "browser_download_url": "file://$work/$top.tar.gz.sig.json"}
  ]
}
EOF

mkdir -p "$work/project"
set +e
env LITEBRISK_IDE_SMOKE_UPDATE="$VALUE" LITEBRISK_IDE_UPDATE_FEED="file://$work/feed.json" LITEBRISK_IDE_UPDATE_TEST_KEY="$pub" \
    LITEBRISK_IDE_CONFIG_DIR="$work/config" HOME="$work/home" \
    timeout "$LIMIT" xvfb-run -a -s "-screen 0 1600x1000x24 -nolisten tcp" "$inst/litebrisk-ide" "$work/project" >"$OUT/UPDATE.log" 2>&1
code=$?
set -e
grep '^smoke-update' "$OUT/UPDATE.log" || true
if [ $code -eq 0 ] && [ "$(cat "$inst/lib/marker.txt")" = new ]; then
    echo "PASS UPDATE"
else
    echo "FAIL UPDATE (exit $code, lib/marker.txt: $(cat "$inst/lib/marker.txt"))"
    exit 1
fi
