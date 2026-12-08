#!/bin/sh
# platen one-line installer: downloads the latest release for this machine, checks its SHA-256
# and runs the bundled packaging/install.sh with sudo.
#
#   curl -fsSL https://raw.githubusercontent.com/berzdev/platen/main/packaging/get.sh | sh
#   curl -fsSL .../get.sh | sh -s -- --no-ocr              options are passed to install.sh
#   curl -fsSL .../get.sh | sh -s -- --version v0.1.0      a specific release
#   curl -fsSL .../get.sh | sh -s -- --uninstall [--purge]
#
# Environment: PLATEN_VERSION (tag, default: latest), PLATEN_REPO (default: berzdev/platen).
set -eu

REPO="${PLATEN_REPO:-berzdev/platen}"
VERSION="${PLATEN_VERSION:-latest}"

say() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

# everything is inside main, so that `curl | sh` has read the whole script before anything runs
main() {
  # options for this script; everything else goes to install.sh
  UNINSTALL=0
  n=$#
  while [ "$n" -gt 0 ]; do
    a="$1"; shift; n=$((n - 1))
    case "$a" in
      --version) [ "$n" -gt 0 ] || die "--version needs a tag, e.g. v0.1.0"; VERSION="$1"; shift; n=$((n - 1)) ;;
      --version=*) VERSION="${a#--version=}" ;;
      --uninstall) UNINSTALL=1; set -- "$@" "$a" ;;
      *) set -- "$@" "$a" ;;
    esac
  done

  if [ "$(id -u)" -eq 0 ]; then SUDO=""
  elif command -v sudo >/dev/null 2>&1; then SUDO="sudo"
  elif command -v doas >/dev/null 2>&1; then SUDO="doas"
  else die "please run as root (no sudo or doas found)"
  fi

  # uninstalling needs no download: the installer keeps a copy of itself
  if [ "$UNINSTALL" -eq 1 ]; then
    [ -x /opt/platen/packaging/install.sh ] || die "platen is not installed (no /opt/platen/packaging/install.sh)"
    # shellcheck disable=SC2086
    exec $SUDO bash /opt/platen/packaging/install.sh "$@" </dev/null
  fi

  [ "$(uname -s)" = Linux ] || die "platen runs on Linux only"
  case "$(uname -m)" in
    x86_64|amd64) ARCH=x86_64 ;;
    aarch64|arm64) ARCH=aarch64 ;;
    *) die "no release build for $(uname -m) (available: x86_64, aarch64); build from source, see docs/install.md" ;;
  esac
  command -v bash >/dev/null 2>&1 || die "bash is required"
  command -v tar >/dev/null 2>&1 || die "tar is required"

  if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL --retry 3 -o "$2" "$1"; }
    # the tag the "latest" page redirects to; no API call, so no rate limit
    latest() { curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest" | sed 's|.*/tag/||'; }
  elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q -O "$2" "$1"; }
    latest() { wget -q -O - "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1; }
  else
    die "curl or wget is required"
  fi
  if command -v sha256sum >/dev/null 2>&1; then sha256() { sha256sum "$1" | awk '{print $1}'; }
  elif command -v shasum >/dev/null 2>&1; then sha256() { shasum -a 256 "$1" | awk '{print $1}'; }
  else die "sha256sum is required"
  fi

  if [ "$VERSION" = latest ]; then
    VERSION="$(latest)" || true
    case "$VERSION" in v[0-9]*) ;; *) die "could not find the latest release of $REPO" ;; esac
  fi
  case "$VERSION" in v*) ;; *) VERSION="v$VERSION" ;; esac
  FILE="platen-${VERSION#v}-linux-$ARCH.tar.gz"
  URL="https://github.com/$REPO/releases/download/$VERSION"

  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  trap 'exit 130' INT TERM
  say "downloading platen $VERSION for $ARCH"
  fetch "$URL/$FILE" "$TMP/$FILE" || die "download failed: $URL/$FILE"
  fetch "$URL/SHA256SUMS" "$TMP/SHA256SUMS" || die "download failed: $URL/SHA256SUMS"
  want="$(awk -v f="$FILE" '$2 == f || $2 == "*" f {print $1}' "$TMP/SHA256SUMS")"
  [ -n "$want" ] || die "$FILE is not listed in SHA256SUMS"
  [ "$(sha256 "$TMP/$FILE")" = "$want" ] || die "checksum mismatch for $FILE"
  say "checksum OK"
  tar -C "$TMP" -xzf "$TMP/$FILE"

  # not exec: the trap removes the download afterwards
  # shellcheck disable=SC2086  # $SUDO is empty when running as root
  $SUDO bash "$TMP/platen/packaging/install.sh" "$@" </dev/null
}

main "$@"
