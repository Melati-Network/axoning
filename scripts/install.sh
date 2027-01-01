#!/bin/sh
set -eu

REPO="${AXONING_REPO:-Melati-Network/axoning}"
VERSION="${AXONING_VERSION:-latest}"
INSTALL_DIR="${AXONING_INSTALL_DIR:-$HOME/.local/bin}"

if [ "${1:-}" = "--help" ] || [ "${1:-}" = "-h" ]; then
  echo "Usage: install.sh [--help]"
  echo "Env: AXONING_REPO=$REPO AXONING_VERSION=$VERSION AXONING_INSTALL_DIR=$INSTALL_DIR"
  exit 0
fi

OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"
case "$OS-$ARCH" in
  linux-x86_64|linux-amd64) TARGET="linux-x86_64" ;;
  linux-aarch64|linux-arm64) TARGET="linux-arm64" ;;
  darwin-arm64|darwin-aarch64) TARGET="macos-arm64" ;;
  *) TARGET="" ;;
esac

mkdir -p "$INSTALL_DIR"
if [ -n "$TARGET" ] && command -v curl >/dev/null 2>&1; then
  if [ "$VERSION" = "latest" ]; then
    URL_BASE="https://github.com/$REPO/releases/latest/download"
    TAG="$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1 || true)"
  else
    URL_BASE="https://github.com/$REPO/releases/download/$VERSION"
    TAG="$VERSION"
  fi
  if [ -n "${TAG:-}" ]; then
    PKG="axoning-${TAG}-${TARGET}"
    TMP="$(mktemp -d)"
    trap 'rm -rf "$TMP"' EXIT HUP INT TERM
    if curl -fsSL "$URL_BASE/$PKG.tar.gz" -o "$TMP/$PKG.tar.gz" && curl -fsSL "$URL_BASE/SHA256SUMS.txt" -o "$TMP/SHA256SUMS.txt"; then
      EXPECTED="$(tr -d '\r' < "$TMP/SHA256SUMS.txt" | grep " $PKG.tar.gz$" | awk '{print $1}' | head -n1 || true)"
      if [ -z "$EXPECTED" ]; then
        echo "error: missing SHA-256 checksum entry for $PKG.tar.gz" >&2
        exit 1
      fi
      if command -v sha256sum >/dev/null 2>&1; then
        ACTUAL="$(sha256sum "$TMP/$PKG.tar.gz" | awk '{print $1}')"
      else
        ACTUAL="$(shasum -a 256 "$TMP/$PKG.tar.gz" | awk '{print $1}')"
      fi
      if [ "$EXPECTED" != "$ACTUAL" ]; then
        echo "error: SHA-256 mismatch for $PKG.tar.gz" >&2
        exit 1
      fi
      tar -C "$TMP" -xzf "$TMP/$PKG.tar.gz"
      install -m 0755 "$TMP/$PKG/axoning" "$INSTALL_DIR/axoning"
      echo "Installed axoning ($TAG, $TARGET) to $INSTALL_DIR/axoning"
      exit 0
    fi
    rm -rf "$TMP"
    trap - EXIT HUP INT TERM
  fi
fi

if command -v cargo >/dev/null 2>&1; then
  echo "Prebuilt binary unavailable; falling back to cargo install..."
  if [ "$VERSION" = "latest" ]; then
    cargo install --git "https://github.com/$REPO.git" --force
  else
    cargo install --git "https://github.com/$REPO.git" --tag "$VERSION" --force
  fi
  exit 0
fi

echo "error: could not download prebuilt binary and cargo is not installed." >&2
exit 1
