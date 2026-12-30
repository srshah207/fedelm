#!/bin/sh
set -eu

REPO="${FEDELM_REPO:-srshah207/fedelm}"
INSTALL_DIR="${FEDELM_INSTALL_DIR:-$HOME/.local/bin}"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin)
    case "$ARCH" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      x86_64) TARGET="x86_64-apple-darwin" ;;
      *) echo "error: unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  Linux)
    case "$ARCH" in
      x86_64|amd64) TARGET="x86_64-unknown-linux-gnu" ;;
      aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
      *) echo "error: unsupported Linux architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "error: unsupported OS: $OS (use fedelm-installer.ps1 on Windows)" >&2
    exit 1
    ;;
esac

if [ -n "${FEDELM_VERSION:-}" ]; then
  case "$FEDELM_VERSION" in
    v*) TAG="$FEDELM_VERSION" ;;
    *) TAG="v$FEDELM_VERSION" ;;
  esac
else
  TAG="$(curl --proto '=https' --tlsv1.2 -fsSL -H 'Accept: application/vnd.github+json' \
    "https://api.github.com/repos/$REPO/releases/latest" \
    | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
fi

if [ -z "$TAG" ]; then
  echo "error: could not determine latest Fedelm release tag" >&2
  exit 1
fi

ARCHIVE="fedelm-${TAG}-${TARGET}.tar.gz"
CHECKSUM="${ARCHIVE}.sha256"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

echo "Downloading Fedelm ${TAG} (${TARGET})..."
curl --proto '=https' --tlsv1.2 -fsSL "${BASE_URL}/${ARCHIVE}" -o "${TMP_DIR}/${ARCHIVE}"
curl --proto '=https' --tlsv1.2 -fsSL "${BASE_URL}/${CHECKSUM}" -o "${TMP_DIR}/${CHECKSUM}"

EXPECTED="$(awk '{print tolower($1); exit}' "${TMP_DIR}/${CHECKSUM}")"
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL="$(sha256sum "${TMP_DIR}/${ARCHIVE}" | awk '{print tolower($1)}')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL="$(shasum -a 256 "${TMP_DIR}/${ARCHIVE}" | awk '{print tolower($1)}')"
else
  echo "error: sha256sum or shasum is required to verify download integrity" >&2
  exit 1
fi

if [ -z "$EXPECTED" ] || [ "$ACTUAL" != "$EXPECTED" ]; then
  echo "error: SHA-256 verification failed for ${ARCHIVE}" >&2
  exit 1
fi

mkdir -p "$TMP_DIR/extract" "$INSTALL_DIR"
tar -C "$TMP_DIR/extract" -xzf "${TMP_DIR}/${ARCHIVE}"
BIN_PATH="$(find "$TMP_DIR/extract" -type f -name fedelm | head -n 1)"
if [ -z "$BIN_PATH" ]; then
  echo "error: archive did not contain fedelm binary" >&2
  exit 1
fi

chmod 0755 "$BIN_PATH"
mv "$BIN_PATH" "${INSTALL_DIR}/fedelm"

echo "Installed Fedelm ${TAG} to ${INSTALL_DIR}/fedelm (SHA-256 verified)."
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *) echo "Add ${INSTALL_DIR} to your PATH to run 'fedelm' directly." ;;
esac
echo "Try it now: fedelm --demo"
