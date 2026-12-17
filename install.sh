#!/bin/sh
# Kortex installer for macOS and Linux.
#
#   curl -fsSL https://raw.githubusercontent.com/vcsoc/kortex/main/install.sh | sh
#
# Downloads the release archive for this computer from GitHub Releases, verifies its SHA-256,
# installs `kortex` (and the desktop explorer `kortex-viewer`) into ~/.local/bin, puts that
# directory on your PATH and registers Kortex with the AI coding tools it finds (`kortex setup`).
# Re-run it at any time to upgrade. Nothing is executed from the indexed projects.
#
# Options (or the matching environment variables):
#   --version vX.Y.Z    KORTEX_VERSION      install this release instead of the latest
#   --dir DIR           KORTEX_INSTALL_DIR  install location (default: ~/.local/bin)
#   --no-modify-path    KORTEX_NO_MODIFY_PATH=1   do not edit shell profiles
#   --no-setup          KORTEX_NO_SETUP=1   do not register with AI tools
#   --no-viewer         KORTEX_NO_VIEWER=1  skip the desktop explorer
#   --uninstall                             remove what this script installed
#   KORTEX_REPO=owner/name   (default vcsoc/kortex)    KORTEX_BASE_URL=<dir with archive + .sha256>
set -eu

REPO="${KORTEX_REPO:-vcsoc/kortex}"
VERSION="${KORTEX_VERSION:-}"
INSTALL_DIR="${KORTEX_INSTALL_DIR:-$HOME/.local/bin}"
BASE_URL="${KORTEX_BASE_URL:-}"
NO_PATH="${KORTEX_NO_MODIFY_PATH:-0}"
NO_SETUP="${KORTEX_NO_SETUP:-0}"
NO_VIEWER="${KORTEX_NO_VIEWER:-0}"
UNINSTALL=0
MARK_BEGIN="# >>> kortex >>>"
MARK_END="# <<< kortex <<<"

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

usage() { sed -n '2,19p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//' || say "See https://github.com/$REPO/blob/main/install.sh"; }

while [ $# -gt 0 ]; do
  case "$1" in
    --version) [ $# -ge 2 ] || die "--version needs a value"; VERSION="$2"; shift 2 ;;
    --dir) [ $# -ge 2 ] || die "--dir needs a value"; INSTALL_DIR="$2"; shift 2 ;;
    --no-modify-path) NO_PATH=1; shift ;;
    --no-setup) NO_SETUP=1; shift ;;
    --no-viewer) NO_VIEWER=1; shift ;;
    --uninstall) UNINSTALL=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1 (try --help)" ;;
  esac
done

# ---- shell profile handling -------------------------------------------------------------
profile_files() {
  case "$(basename "${SHELL:-sh}")" in
    zsh) printf '%s\n' "${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash) if [ "$(uname -s)" = Darwin ]; then printf '%s\n' "$HOME/.bash_profile"; else printf '%s\n' "$HOME/.bashrc"; fi ;;
    fish) printf '%s\n' "$HOME/.config/fish/conf.d/kortex.fish" ;;
    *) printf '%s\n' "$HOME/.profile" ;;
  esac
}

remove_profile_block() {
  for f in "$HOME/.zshrc" "${ZDOTDIR:-$HOME}/.zshrc" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.profile" "$HOME/.config/fish/conf.d/kortex.fish"; do
    [ -f "$f" ] || continue
    grep -qF "$MARK_BEGIN" "$f" 2>/dev/null || continue
    tmp="$f.kortex.$$"
    awk -v b="$MARK_BEGIN" -v e="$MARK_END" '$0==b{skip=1} !skip{print} $0==e{skip=0}' "$f" > "$tmp" && cat "$tmp" > "$f"
    rm -f "$tmp"
    say "Removed the PATH entry from $f"
  done
}

add_to_path() {
  case ":$PATH:" in *":$INSTALL_DIR:"*) return 0 ;; esac
  [ "$NO_PATH" = 1 ] && { say "Add $INSTALL_DIR to your PATH to run kortex from anywhere."; return 0; }
  f="$(profile_files)"
  mkdir -p "$(dirname "$f")"
  if [ -f "$f" ] && grep -qF "$MARK_BEGIN" "$f"; then return 0; fi
  # shellcheck disable=SC2016,SC2094  # $PATH must stay literal in the profile; the grep above only reads
  {
    printf '\n%s\n' "$MARK_BEGIN"
    if [ "$(basename "$f")" = kortex.fish ]; then
      printf 'fish_add_path "%s"\n' "$INSTALL_DIR"
    else
      printf 'export PATH="%s:$PATH"\n' "$INSTALL_DIR"
    fi
    printf '%s\n' "$MARK_END"
  } >> "$f"
  say "Added $INSTALL_DIR to your PATH in $f (open a new terminal to pick it up)."
}

if [ "$UNINSTALL" = 1 ]; then
  rm -f "$INSTALL_DIR/kortex" "$INSTALL_DIR/kortex-viewer"
  remove_profile_block
  say "Kortex removed from $INSTALL_DIR."
  say "AI-tool registrations made by 'kortex setup' are left in place; remove the 'kortex' entry from"
  say "your client's MCP settings (backups are kept beside each file as *.kortex-backup)."
  say "Project indexes live in each project's .kortex folder; delete those if you no longer want them."
  exit 0
fi

# ---- detect platform -----------------------------------------------------------------------
os="$(uname -s)"
arch="$(uname -m)"
case "$arch" in
  arm64|aarch64) arch=aarch64 ;;
  x86_64|amd64) arch=x86_64 ;;
  *) die "unsupported CPU architecture: $arch" ;;
esac
case "$os" in
  Darwin)
    # An x86_64 shell on Apple silicon (Rosetta) should still get the native build.
    if [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then arch=aarch64; fi
    target="$arch-apple-darwin" ;;
  Linux)
    if command -v ldd >/dev/null 2>&1 && ldd --version 2>&1 | grep -qi musl; then
      die "musl-based Linux (for example Alpine) is not supported by the prebuilt binaries; build from source: cargo build --release -p kortex-cli"
    fi
    target="$arch-unknown-linux-gnu" ;;
  *) die "unsupported operating system: $os (Windows: use install.ps1)" ;;
esac

# ---- download helpers ------------------------------------------------------------------------
if command -v curl >/dev/null 2>&1; then
  fetch() { curl -fsSL --retry 3 --proto '=https,file' --tlsv1.2 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
  fetch() { wget -q -O "$2" "$1"; }
else
  die "curl or wget is required"
fi

latest_tag() {
  if command -v curl >/dev/null 2>&1; then
    url="$(curl -fsSLI --retry 3 -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest")" || return 1
    case "$url" in */releases/tag/*) printf '%s\n' "${url##*/}" ;; *) return 1 ;; esac
  else
    wget -q -O - "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1
  fi
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | cut -d ' ' -f 1
  elif command -v openssl >/dev/null 2>&1; then openssl dgst -sha256 "$1" | sed 's/^.*= //'
  else die "no SHA-256 tool found (sha256sum, shasum or openssl)"; fi
}

if [ -z "$VERSION" ]; then
  VERSION="$(latest_tag)" || die "could not find the latest release of $REPO (has one been published yet? try --version vX.Y.Z)"
  [ -n "$VERSION" ] || die "could not find the latest release of $REPO"
fi
case "$VERSION" in v*) ;; *) VERSION="v$VERSION" ;; esac
case "$VERSION" in *[!A-Za-z0-9._+-]*) die "invalid version: $VERSION" ;; esac

name="kortex-$VERSION-$target"
[ -n "$BASE_URL" ] || BASE_URL="https://github.com/$REPO/releases/download/$VERSION"

work="$(mktemp -d "${TMPDIR:-/tmp}/kortex-install.XXXXXX")"
trap 'rm -rf "$work"' EXIT INT TERM

say "Installing Kortex $VERSION for $target"
fetch "$BASE_URL/$name.tar.gz" "$work/$name.tar.gz" || die "download failed: $BASE_URL/$name.tar.gz"
fetch "$BASE_URL/$name.tar.gz.sha256" "$work/$name.sha256" || die "checksum download failed: $BASE_URL/$name.tar.gz.sha256"

expected="$(cut -d ' ' -f 1 < "$work/$name.sha256" | tr 'A-F' 'a-f')"
case "$expected" in *[!0-9a-f]*|"") die "checksum file is malformed" ;; esac
[ "${#expected}" = 64 ] || die "checksum file is malformed"
actual="$(sha256_of "$work/$name.tar.gz")"
[ "$actual" = "$expected" ] || die "SHA-256 mismatch for $name.tar.gz (expected $expected, got $actual); nothing was installed"
say "Checksum verified."

# Refuse archives that try to write outside the extraction directory.
if tar -tzf "$work/$name.tar.gz" | grep -Eq '(^/|(^|/)\.\.(/|$))'; then die "archive contains unsafe paths; nothing was installed"; fi
mkdir "$work/x"
tar -xzf "$work/$name.tar.gz" -C "$work/x" --no-same-owner 2>/dev/null || tar -xzf "$work/$name.tar.gz" -C "$work/x"
src="$work/x/$name"
[ -f "$src/kortex" ] || die "archive does not contain the kortex binary"

# ---- install ---------------------------------------------------------------------------------
mkdir -p "$INSTALL_DIR"
install_bin() {
  # Write beside the target and rename, so a running copy is never overwritten in place.
  cp "$1" "$INSTALL_DIR/.$2.new.$$"
  chmod 755 "$INSTALL_DIR/.$2.new.$$"
  if [ "$os" = Darwin ]; then
    xattr -d com.apple.quarantine "$INSTALL_DIR/.$2.new.$$" 2>/dev/null || true
    codesign --force -s - -i "com.vcsoc.$2" "$INSTALL_DIR/.$2.new.$$" >/dev/null 2>&1 || warn "could not ad-hoc sign $2; macOS may refuse to run it"
  fi
  mv -f "$INSTALL_DIR/.$2.new.$$" "$INSTALL_DIR/$2"
}
install_bin "$src/kortex" kortex
say "Installed $INSTALL_DIR/kortex"
if [ "$NO_VIEWER" != 1 ] && [ -f "$src/kortex-viewer" ]; then
  install_bin "$src/kortex-viewer" kortex-viewer
  say "Installed $INSTALL_DIR/kortex-viewer (desktop graph explorer)"
  if [ "$os" = Linux ] && command -v ldd >/dev/null 2>&1 && ldd "$INSTALL_DIR/kortex-viewer" 2>/dev/null | grep -q 'not found'; then
    warn "the desktop explorer needs system libraries that are missing (WebKitGTK 4.1 and GTK 3)."
    warn "Debian/Ubuntu: sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0   Fedora: sudo dnf install webkit2gtk4.1 gtk3"
    warn "Until then 'kortex view --browser' shows the same explorer in your web browser."
  fi
fi

add_to_path

# ---- verify and set up --------------------------------------------------------------------------
"$INSTALL_DIR/kortex" --version >/dev/null 2>&1 || die "the installed binary does not run on this system"
say "$("$INSTALL_DIR/kortex" --version) is ready."

if [ "$NO_SETUP" != 1 ]; then
  say ""
  say "Registering Kortex with the AI coding tools found on this computer (kortex setup)..."
  say "(Existing settings are backed up as *.kortex-backup; re-run with --no-setup to skip this.)"
  if ! "$INSTALL_DIR/kortex" setup; then
    warn "'kortex setup' did not finish; run it again later, or 'kortex setup --dry-run' to see what it would change."
  fi
fi

cat <<EOF

Done. Next steps (in a new terminal if kortex is not found yet):
  cd /path/to/your/project
  kortex index .        # build the knowledge graph (local, nothing is uploaded)
  kortex view           # open the graph explorer
Upgrade by running the installer again. Uninstall: sh install.sh --uninstall
EOF
