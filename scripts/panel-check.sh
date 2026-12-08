#!/bin/sh
# Opens every panel once in a short, silent benchmark. The Shader Categories check opens Effects only.
# Usage: scripts/panel-check.sh [path/to/Phosphor.app or phosphor executable]
#        scripts/panel-check.sh --shader-categories
BIN=${1:-dist/Phosphor.app/Contents/MacOS/Phosphor}
TAB=all
SECONDS_TO_RUN=7
LAUNCH_TIMEOUT=180
PROFILE=panel-check
OS=$(uname -s)
if [ "$BIN" = --shader-categories ]; then
  if [ "$OS" != Darwin ]; then
    echo "PANEL_CHECK failed: the Shader Categories test bundle requires macOS" >&2
    exit 1
  fi
  ROOT=$(CDPATH='' cd "$(dirname "$0")/.." && pwd -P) || exit 1
  BIN="$ROOT/dist/Phosphor Shader Categories.app"
  TAB=Effects
  SECONDS_TO_RUN=3.2
  LAUNCH_TIMEOUT=30
  PROFILE=shader-categories-check
fi

APP=
if [ "$OS" = Darwin ]; then
  case "$BIN" in
    *.app) APP=$BIN ;;
    *.app/Contents/MacOS/*) APP=${BIN%/Contents/MacOS/*} ;;
  esac
  case "$APP" in
    ""|/*) ;;
    *) APP=$PWD/$APP ;;
  esac
fi
T=$(command -v timeout || command -v gtimeout || true)
run() {
  H=$(mktemp -d) || return 1
  set -- --bench "$SECONDS_TO_RUN" --tab "$TAB"
  [ "$TAB" = all ] || set -- "$@" --window 900x650
  if [ -n "$APP" ]; then
    if [ ! -f "$APP/Contents/Info.plist" ]; then
      echo "PANEL_CHECK failed: missing app bundle at $APP" >&2
      rmdir "$H"
      return 1
    fi
    : > "$H/stdout"
    : > "$H/stderr"
    # Launch Services gives the test a desktop session. A direct executable launch inherits the shell's sandbox.
    if ! ${T:+"$T" "$LAUNCH_TIMEOUT"} /usr/bin/open -n -g -W -a "$APP" \
      --env "PHOSPHOR_PROFILE=$PROFILE" --env PHOSPHOR_NO_UPDATE_CHECK=1 \
      --stdout "$H/stdout" --stderr "$H/stderr" --args "$@"; then
      echo "PANEL_CHECK failed: could not complete the Launch Services run for $APP" >&2
      cat "$H/stderr" >&2
      rm -rf "$H"
      return 1
    fi
    OUT=$(cat "$H/stdout" "$H/stderr")
  else
    OUT=$(PHOSPHOR_PROFILE=$PROFILE PHOSPHOR_NO_UPDATE_CHECK=1 ${T:+"$T" "$LAUNCH_TIMEOUT"} "$BIN" "$@" 2>&1)
  fi
  rm -rf "$H"
  TABS=$(printf '%s\n' "$OUT" | grep -c '^TAB ')
  TOTAL=$(printf '%s\n' "$OUT" | sed -n 's/^TAB_TOTAL //p')
}
bad() {
  printf '%s\n' "$OUT" | grep -q 'panicked' || ! printf '%s\n' "$OUT" | grep -q '^SUMMARY ' || \
    { [ "$TAB" = all ] && [ "$TABS" != "$TOTAL" ]; } || \
    { [ "$TAB" != all ] && ! printf '%s\n' "$OUT" | grep -Eq '^OUTPUT_FRAMES .* engine: frames=[1-9]'; }
}
run || exit 1
# Legacy executable checks can stall while the screen is busy. Bundle checks launch once.
if [ -z "$APP" ] && bad && ! printf '%s\n' "$OUT" | grep -q 'panicked'; then
  echo "panel check: no result (stalled?), trying again"
  run || exit 1
fi
if bad; then
  printf '%s\n' "$OUT" | tail -12 >&2
  if [ "$TAB" = all ]; then
    echo "PANEL_CHECK failed (after $TABS panels)" >&2
  else
    echo "PANEL_CHECK failed ($TAB)" >&2
  fi
  exit 1
fi
if [ "$TAB" = all ]; then
  echo "PANEL_CHECK ok ($TABS panels)"
else
  echo "PANEL_CHECK ok ($TAB)"
fi
