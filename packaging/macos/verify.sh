#!/usr/bin/env bash
# Check the macOS release artifact exactly as users download it:
#
#   $DIST/artcraft-launcher-<version>-macos-<arch>.dmg   signed, notarized, ticket stapled; the
#                                                       app inside is Developer ID signed with the
#                                                       hardened runtime and carries every arch
#
# Usage: packaging/macos/verify.sh [--arch universal|aarch64|x86_64]
#
# With a real signing identity and notarization credentials in the environment (the same
# MACOS_SIGN_IDENTITY / APPLE_ID / APPLE_PASSWORD / APPLE_TEAM_ID that package.sh uses), every
# check is strict and a failure exits non-zero. Without them (local ad-hoc builds, or a release run
# whose secrets are missing) only the signature's integrity is checked and the rest is a warning,
# matching package.sh. Nothing here reads or prints a secret's value; it only tests whether one is set.
set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"

PKG=artcraft-launcher
GATEWAY_BIN=craft-ai-mcp
APP_NAME="ArtCraft Launcher"

ARCH=universal
while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch)
      [[ $# -ge 2 ]] || { echo "error: --arch requires a value" >&2; exit 2; }
      ARCH="$2"
      shift 2
      ;;
    -h | --help) sed -n '2,14p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
case "$ARCH" in
  universal) WANT_ARCHS="arm64 x86_64" ;;
  aarch64) WANT_ARCHS="arm64" ;;
  x86_64) WANT_ARCHS="x86_64" ;;
  *) echo "unknown --arch $ARCH" >&2; exit 2 ;;
esac

DMG="$DIST/$PKG-$VERSION-macos-$ARCH.dmg"
IDENTITY="${MACOS_SIGN_IDENTITY:--}"
STRICT=0
if [[ "$IDENTITY" != "-" ]] && [[ -n "${APPLE_ID:-}" ]] && [[ -n "${APPLE_PASSWORD:-}" ]] && [[ -n "${APPLE_TEAM_ID:-}" ]]; then
  STRICT=1
fi

FAILED=0
fail() {
  if [[ "$STRICT" = 1 ]]; then
    echo "error: $*" >&2
    FAILED=1
  else
    warn "$* (expected without signing secrets)"
  fi
}

# spctl's online ticket lookup can lag a few seconds behind notarytool's "Accepted".
assess() {
  local out attempt tries=1
  [[ "$STRICT" = 1 ]] && tries=5
  for attempt in $(seq "$tries"); do
    if out="$(spctl "$@" 2>&1)"; then
      printf '%s\n' "$out"
      return 0
    fi
    [[ "$attempt" = "$tries" ]] || sleep 10
  done
  printf '%s\n' "$out"
  return 1
}

# `stapler validate` fetches the ticket from Apple's CloudKit, and a dropped connection there
# (NSURLErrorDomain -1005, "Error 68") fails it although the ticket is stapled. Retry like
# package.sh's stapler_retry; a missing or bad ticket still fails every try.
stapler_validate() {
  local try
  for try in 1 2 3 4; do
    xcrun stapler validate "$1" && return 0
    [[ "$try" = 4 ]] && break
    echo "stapler validate failed (try $try of 4); retrying in $((try * 20)) s" >&2
    sleep $((try * 20))
  done
  return 1
}

if [[ ! -f "$DMG" ]]; then
  echo "error: missing $DMG" >&2
  exit 1
fi

WORK="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/$PKG-verify.XXXXXX")"
MNT="$WORK/mnt"
MOUNTED=0
cleanup() {
  if [[ "$MOUNTED" = 1 ]]; then
    hdiutil detach "$MNT" -quiet >/dev/null 2>&1 \
      || hdiutil detach -force "$MNT" -quiet >/dev/null 2>&1 \
      || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

# ---- DMG ---------------------------------------------------------------------------------------
echo "==> $(basename "$DMG")"
codesign --verify --strict --verbose=2 "$DMG"
if [[ "$STRICT" = 1 ]]; then
  stapler_validate "$DMG" || fail "no notarization ticket stapled to the DMG"
  assess --assess --type open --context context:primary-signature -vv "$DMG" \
    || fail "Gatekeeper rejects the DMG"
fi

# ---- the app inside ----------------------------------------------------------------------------
mkdir -p "$MNT"
hdiutil attach "$DMG" -readonly -nobrowse -noautoopen -mountpoint "$MNT" -quiet
MOUNTED=1
APP="$MNT/$APP_NAME.app"
EXE="$APP/Contents/MacOS/$APP_NAME"
GATEWAY="$APP/Contents/MacOS/$GATEWAY_BIN"
for required_bin in "$EXE" "$GATEWAY"; do
  if [[ ! -f "$required_bin" || ! -x "$required_bin" ]]; then
    echo "error: $(basename "$DMG") lacks executable ${required_bin#"$MNT/"}" >&2
    exit 1
  fi
done
echo "==> $APP_NAME.app"

check_macho_arch() {
  local bin="$1" info archs
  info="$(lipo -info "$bin")"
  archs="$(lipo -archs "$bin" | tr ' ' '\n' | awk 'NF' | LC_ALL=C sort | paste -sd ' ' -)"
  if [[ "$archs" != "$WANT_ARCHS" ]]; then
    echo "error: ${bin#"$MNT/"} has $archs, expected $WANT_ARCHS" >&2
    exit 1
  fi
  if [[ "$ARCH" != universal && "$info" != "Non-fat file:"* ]]; then
    echo "error: ${bin#"$MNT/"} must be a thin (non-fat) Mach-O for --arch $ARCH ($info)" >&2
    exit 1
  fi
  if [[ "$ARCH" = universal && "$info" != "Architectures in the fat file:"* ]]; then
    echo "error: ${bin#"$MNT/"} must be a universal (fat) Mach-O for --arch $ARCH ($info)" >&2
    exit 1
  fi
}

checked_bins=0
for bin in "$APP/Contents/MacOS"/*; do
  [[ -f "$bin" && -x "$bin" ]] || continue
  checked_bins=$((checked_bins + 1))
  check_macho_arch "$bin"
done
if [[ "$checked_bins" -eq 0 ]]; then
  echo "error: $(basename "$DMG") has no executables in $APP_NAME.app/Contents/MacOS" >&2
  exit 1
fi

if /usr/libexec/PlistBuddy -c 'Print :LSUIElement' "$APP/Contents/Info.plist" >/dev/null 2>&1; then
  echo "error: Info.plist sets LSUIElement; the launcher must stay a normal Dock app" >&2
  exit 1
fi

# Integrity first: this must hold even for ad-hoc builds, and with --strict, on the app in the
# image and on a copy installed from it with ditto. A valid DMG signature says nothing about the
# bundle inside: the old makehybrid image gave every file a com.apple.FinderInfo, which strict
# mode rejects as "detritus".
codesign --verify --strict --deep --verbose=2 "$APP"
ditto "$APP" "$WORK/copy/$APP_NAME.app"
codesign --verify --strict --deep --verbose=2 "$WORK/copy/$APP_NAME.app"
details="$(codesign -d --verbose=2 "$APP" 2>&1)"
printf '%s\n' "$details" | grep -E '^(Identifier|Format|CodeDirectory|Authority|Timestamp|TeamIdentifier)[= ]' || true

printf '%s\n' "$details" | grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*runtime' \
  || fail "$APP_NAME.app is not signed with the hardened runtime"
printf '%s\n' "$details" | grep -q '^Authority=Developer ID Application:' \
  || fail "$APP_NAME.app is not signed with a Developer ID Application identity"
printf '%s\n' "$details" | grep -q '^Timestamp=' \
  || fail "$APP_NAME.app signature has no secure timestamp"
if [[ -n "${APPLE_TEAM_ID:-}" ]]; then
  printf '%s\n' "$details" | grep -qx "TeamIdentifier=$APPLE_TEAM_ID" \
    || fail "$APP_NAME.app is signed by a different team"
fi
if [[ "$STRICT" = 1 ]]; then
  stapler_validate "$APP" || fail "no notarization ticket stapled to $APP_NAME.app"
  if gk="$(assess --assess --type execute -vv "$APP")"; then
    printf '%s\n' "$gk"
    printf '%s\n' "$gk" | grep -q 'source=Notarized Developer ID' \
      || fail "Gatekeeper accepts $APP_NAME.app but not as notarized"
  else
    printf '%s\n' "$gk"
    fail "Gatekeeper rejects $APP_NAME.app (not notarized?)"
  fi
fi

if [[ "$FAILED" != 0 ]]; then
  echo "error: macOS artifacts failed verification" >&2
  exit 1
fi

# Smoke-test the installed copy only after every trust check has passed.
HOST_ARCH="$(uname -m)"
COPY_EXE="$WORK/copy/$APP_NAME.app/Contents/MacOS/$APP_NAME"
if [[ "$ARCH" = universal || ( "$ARCH" = aarch64 && "$HOST_ARCH" = arm64 ) || ( "$ARCH" = x86_64 && "$HOST_ARCH" = x86_64 ) ]]; then
  "$COPY_EXE" --version
elif [[ "$ARCH" = x86_64 ]] && arch -x86_64 /usr/bin/true 2>/dev/null; then
  arch -x86_64 "$COPY_EXE" --version
elif [[ "$ARCH" = x86_64 ]]; then
  warn "macOS: skipped $APP_NAME --version (cannot execute $ARCH binary on $HOST_ARCH host without Rosetta)"
else
  warn "macOS: skipped $APP_NAME --version (cannot execute $ARCH binary on $HOST_ARCH host)"
fi

if [[ "$STRICT" = 1 ]]; then
  result="signed (Developer ID, hardened runtime), notarized; DMG and app stapled"
else
  result="signature intact; Developer ID and notarization not required (no signing secrets)"
fi
echo "==> verified: $result"
if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
  echo "- macOS \`$(basename "$DMG")\`: $result" >>"$GITHUB_STEP_SUMMARY"
fi
