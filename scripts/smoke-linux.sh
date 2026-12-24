#!/bin/sh
# Runs UI smokes on Linux on a display of their own (Xvfb), each on a fresh folder (empty, or a
# copy of examples/demo_project, as docs/testing.md says) with its own settings folder, and
# prints a line per smoke:
#   PASS/FAIL/TIMEOUT <name> (<seconds>s)
# The output of each is kept in $OUT/<name>.log. Needs xvfb-run, and xdotool for the smokes
# that click or type.
#
# Usage (from the repository root, after
#   cargo build --profile smoke -p litebrisk-ide --features smoke):
#   scripts/smoke-linux.sh [NAME[=VALUE] ...]
# Without names it runs every smoke documented as `LITEBRISK_IDE_SMOKE_<NAME>=1` in
# docs/testing.md. A NAME alone means NAME=1.
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
EXE="$ROOT/target/smoke/litebrisk-ide"
OUT=${OUT:-/tmp/litebrisk-smokes}
LIMIT=${LIMIT:-240}
mkdir -p "$OUT"
[ -x "$EXE" ] || { echo "build the smoke exe first: $EXE is missing" >&2; exit 2; }
if [ $# -eq 0 ]; then
    set -- $(grep -o '^### `LITEBRISK_IDE_SMOKE_[A-Z0-9_]*=1' "$ROOT/docs/testing.md" | sed 's/^### `LITEBRISK_IDE_SMOKE_//')
fi
fails=0
for spec in "$@"; do
    case "$spec" in *=*) name=${spec%%=*}; value=${spec#*=} ;; *) name=$spec; value=1 ;; esac
    work=$(mktemp -d "${TMPDIR:-/tmp}/litebrisk-smoke-$name-XXXXXX")
    if awk -v s="SMOKE_$name=" '/^### /{on = index($0, s)} on && /^(Folder: empty|On an empty folder)/{found = 1} END{exit !found}' "$ROOT/docs/testing.md"; then
        mkdir "$work/project"
    else
        cp -r "$ROOT/examples/demo_project" "$work/project"
    fi
    start=$(date +%s)
    # The folder above the home is never trusted as a whole, and the project is not to be in it.
    env "LITEBRISK_IDE_SMOKE_$name=$value" LITEBRISK_IDE_CONFIG_DIR="$work/config" HOME="$work/home/user" \
        timeout "$LIMIT" xvfb-run -a -s "-screen 0 1600x1000x24 -nolisten tcp" "$EXE" "$work/project" >"$OUT/$name.log" 2>&1
    code=$?
    secs=$(( $(date +%s) - start ))
    if [ $code -eq 0 ] && ! grep -q "panicked at" "$OUT/$name.log"; then
        echo "PASS $name (${secs}s)"
    elif [ $code -eq 124 ]; then
        echo "TIMEOUT $name (${secs}s)"; fails=$((fails + 1))
    else
        echo "FAIL $name exit $code (${secs}s)"; fails=$((fails + 1))
    fi
    rm -rf "$work"
done
[ $fails -eq 0 ]
