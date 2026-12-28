#!/bin/sh
set -eu

REPO="maxy618/vexo"
INSTALL_DIR="${VEXO_INSTALL_DIR:-$HOME/.local/bin}"

case "$(uname -s)" in
  Linux) ;;
  *)
    echo "vexo supports Linux only (detected $(uname -s))." >&2
    exit 1
    ;;
esac

case "$(uname -m)" in
  x86_64|amd64) TARGET="x86_64-unknown-linux-gnu" ;;
  aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
  *)
    echo "Unsupported CPU architecture: $(uname -m)" >&2
    exit 1
    ;;
esac

fetch() {
  url="$1"
  dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$dest"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$dest" "$url"
  else
    echo "Install needs curl or wget." >&2
    exit 1
  fi
}

if [ -n "${VEXO_VERSION:-}" ]; then
  TAG="v${VEXO_VERSION#v}"
else
  META="$(mktemp)"
  fetch "https://api.github.com/repos/${REPO}/releases/latest" "$META"
  TAG="$(sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$META" | head -n 1)"
  rm -f "$META"
  if [ -z "$TAG" ]; then
    echo "Could not resolve latest vexo release." >&2
    exit 1
  fi
fi

TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT INT TERM

ARCHIVE="vexo-${TAG}-${TARGET}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

echo "Downloading vexo ${TAG} (${TARGET})..."
fetch "${BASE_URL}/${ARCHIVE}" "${TMPDIR}/${ARCHIVE}"
fetch "${BASE_URL}/SHA256SUMS.txt" "${TMPDIR}/SHA256SUMS.txt"

EXPECTED="$(awk -v name="$ARCHIVE" '$2 == name || $2 == "*"name { print $1; exit }' "${TMPDIR}/SHA256SUMS.txt")"
if [ -z "$EXPECTED" ]; then
  echo "Missing checksum for ${ARCHIVE}." >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL="$(sha256sum "${TMPDIR}/${ARCHIVE}" | awk '{ print $1 }')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL="$(shasum -a 256 "${TMPDIR}/${ARCHIVE}" | awk '{ print $1 }')"
else
  echo "Install needs sha256sum or shasum to verify the download." >&2
  exit 1
fi

if [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "SHA256 mismatch for ${ARCHIVE}." >&2
  exit 1
fi

tar -xzf "${TMPDIR}/${ARCHIVE}" -C "$TMPDIR"
mkdir -p "$INSTALL_DIR"
install -m 0755 "${TMPDIR}/vexo" "${INSTALL_DIR}/vexo"

"${INSTALL_DIR}/vexo" --version

case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    echo "Add ${INSTALL_DIR} to PATH:"
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac
