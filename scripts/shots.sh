#!/usr/bin/env bash
# Regenerate the showcase screenshots into assets/ using shot.py.
#
# Layouts: cpu (default stack), stacked disks+filesystems, two-column
# cpu+mem/mhz, and cpu+processes. Cell grid is 11x25 px, matching the
# historical assets/*.png, so SHOT_SIZE defaults to 19 with DejaVu Sans
# Mono (the SHOT_FONT default of shot.py, Hack, is often missing).
#
# Usage: shots.sh [-w SECS] [DIR]
#        -w SECS  seconds mtmon runs before the first capture (default
#                 60); longer runs fill the history graphs.
#        DIR      output directory (default assets/)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WAIT=60
OUT_DIR=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        -w|--wait) WAIT="$2"; shift 2 ;;
        *)         OUT_DIR="$1"; shift ;;
    esac
done
OUT_DIR="${OUT_DIR:-$ROOT/assets}"

[[ "$WAIT" =~ ^[0-9]+(\.[0-9]+)?$ ]] || {
    echo "error: -w takes a number of seconds" >&2
    exit 1
}

BIN="${MTMON_BIN:-$ROOT/target/debug/mtmon}"
if [[ ! -x "$BIN" ]]; then
    echo "error: no mtmon binary at $BIN (run cargo build first)" >&2
    exit 1
fi

DEJAVU="/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf"
[[ -f "$DEJAVU" ]] && export SHOT_FONT="$DEJAVU"
export SHOT_SIZE="${SHOT_SIZE:-19}"

mkdir -p "$OUT_DIR"
python3 "$ROOT/scripts/shot.py" "$OUT_DIR/cpu.png"     150 26 "$WAIT"
python3 "$ROOT/scripts/shot.py" "$OUT_DIR/stack.png"   150 34 "$WAIT" d j
python3 "$ROOT/scripts/shot.py" "$OUT_DIR/columns.png" 200 38 "$WAIT" m M '|'
python3 "$ROOT/scripts/shot.py" "$OUT_DIR/proc.png"    150 26 "$WAIT" p