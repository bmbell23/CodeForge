#!/usr/bin/env bash
# Ensure CodeForge's runtime dependencies exist. Idempotent: safe to re-run
# after a VM reinstall wipes the ones that live under $HOME.
#
# Two deps are fragile because they are NOT Debian packages here and live under
# $HOME, so a reprovision won't restore them:
#   - nvim          the editor pane (installed as a release tarball -> ~/.local/nvim)
#   - tree-sitter   nvim-treesitter's `main` branch shells out to it to compile
#                   parsers (npm -g; the release binary on macOS)
#   - rg (ripgrep)  Telescope live_grep needs it (installed as a static binary)
#
# Everything else CodeForge needs (git cc make curl node npm unzip tar)
# comes from the system image (macOS: Xcode command line tools); this script only warns if any are missing.
set -euo pipefail

BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
NVIM_DIR="$HOME/.local/nvim"
mkdir -p "$BIN_DIR"

have() { command -v "$1" >/dev/null 2>&1; }

OS="$(uname -s)"
echo "==> Checking system deps"
# macOS puts stubs for git/cc/make on PATH that only pop up an install dialog,
# so `have` can't tell whether the tools are really there. Ask xcode-select.
if [ "$OS" = Darwin ] && ! xcode-select -p >/dev/null 2>&1; then
  echo "   ERROR: Apple's command line tools are missing. Run: xcode-select --install" >&2
  echo "   then re-run this script." >&2
  exit 1
fi
missing=()
for b in git cc make curl node npm tar; do
  have "$b" || missing+=("$b")
done
if [ "${#missing[@]}" -gt 0 ]; then
  echo "   WARNING: missing system deps: ${missing[*]}"
  if [ "$OS" = Darwin ]; then
    echo "   node/npm: brew install node (or nvm)"
  else
    echo "   install (Debian): sudo apt-get install -y git build-essential curl tar"
    echo "   node/npm: via nvm"
  fi
fi

# --- nvim -------------------------------------------------------------------
if have nvim; then
  echo "==> nvim present: $(nvim --version | head -1)"
else
  echo "==> Installing neovim -> $NVIM_DIR"
  arch="$OS-$(uname -m)"
  case "$arch" in
    Linux-x86_64)  asset="nvim-linux-x86_64.tar.gz" ;;
    Linux-aarch64) asset="nvim-linux-arm64.tar.gz" ;;
    Darwin-arm64)  asset="nvim-macos-arm64.tar.gz" ;;
    Darwin-x86_64) asset="nvim-macos-x86_64.tar.gz" ;;
    *) echo "   ERROR: unsupported platform $arch; install nvim manually" >&2; exit 1 ;;
  esac
  tmp="$(mktemp -d)"
  curl -fsSL -o "$tmp/nvim.tar.gz" \
    "https://github.com/neovim/neovim/releases/latest/download/$asset"
  rm -rf "$NVIM_DIR"
  mkdir -p "$NVIM_DIR"
  tar xzf "$tmp/nvim.tar.gz" -C "$NVIM_DIR" --strip-components=1
  ln -sfn "$NVIM_DIR/bin/nvim" "$BIN_DIR/nvim"
  rm -rf "$tmp"
  echo "   installed: $("$BIN_DIR/nvim" --version | head -1)"
fi

# --- ripgrep (rg) -----------------------------------------------------------
# Telescope's live_grep (Ctrl-Shift-F) needs it; standalone VMs often lack it.
if have rg; then
  echo "==> ripgrep present: $(rg --version | head -1)"
else
  echo "==> Installing ripgrep -> $BIN_DIR/rg"
  rgver="14.1.1"
  case "$OS-$(uname -m)" in
    Linux-x86_64)  rgasset="ripgrep-${rgver}-x86_64-unknown-linux-musl.tar.gz" ;;
    Linux-aarch64) rgasset="ripgrep-${rgver}-aarch64-unknown-linux-gnu.tar.gz" ;;
    Darwin-arm64)  rgasset="ripgrep-${rgver}-aarch64-apple-darwin.tar.gz" ;;
    Darwin-x86_64) rgasset="ripgrep-${rgver}-x86_64-apple-darwin.tar.gz" ;;
    *)             rgasset="" ;;
  esac
  if [ -n "$rgasset" ]; then
    tmp="$(mktemp -d)"
    if curl -fsSL -o "$tmp/rg.tar.gz" \
        "https://github.com/BurntSushi/ripgrep/releases/download/${rgver}/${rgasset}"; then
      tar xzf "$tmp/rg.tar.gz" -C "$tmp"
      rgbin="$(find "$tmp" -name rg -type f | head -1)"
      if [ -n "$rgbin" ]; then
        cp "$rgbin" "$BIN_DIR/rg" && chmod +x "$BIN_DIR/rg"
        echo "   installed: $("$BIN_DIR/rg" --version | head -1)"
      else
        echo "   WARNING: rg not found in the archive; grep will be limited"
      fi
    else
      echo "   WARNING: ripgrep download failed; grep in the editor will be limited"
    fi
    rm -rf "$tmp"
  else
    echo "   WARNING: no ripgrep build for $(uname -m); install rg manually"
  fi
fi

# --- tree-sitter CLI --------------------------------------------------------
if have tree-sitter; then
  echo "==> tree-sitter present: $(tree-sitter --version)"
elif [ "$OS" = Darwin ]; then
  # The official binary, not npm: a Mac often has no node, and with the node
  # installer's root-owned prefix `npm -g` needs sudo.
  echo "==> Installing tree-sitter CLI -> $BIN_DIR/tree-sitter"
  case "$(uname -m)" in
    arm64) tsasset="tree-sitter-macos-arm64.gz" ;;
    *)     tsasset="tree-sitter-macos-x64.gz" ;;
  esac
  tmp="$(mktemp -d)"
  if curl -fsSL -o "$tmp/ts.gz" \
      "https://github.com/tree-sitter/tree-sitter/releases/latest/download/$tsasset" \
    && gunzip -c "$tmp/ts.gz" >"$tmp/tree-sitter"; then
    chmod +x "$tmp/tree-sitter" && mv "$tmp/tree-sitter" "$BIN_DIR/tree-sitter"
    echo "   installed: $("$BIN_DIR/tree-sitter" --version)"
  else
    echo "   WARNING: tree-sitter download failed; treesitter parsers won't build"
  fi
  rm -rf "$tmp"
elif have npm; then
  echo "==> Installing tree-sitter CLI (npm -g)"
  npm install -g tree-sitter-cli
  echo "   installed: $(tree-sitter --version 2>/dev/null || echo '(check PATH)')"
else
  echo "   WARNING: npm missing; cannot install tree-sitter CLI (treesitter parsers won't build)"
fi

echo
echo "Done. Deps ready. Ensure $BIN_DIR is on PATH, then: forge"
