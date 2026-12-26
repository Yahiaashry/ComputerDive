#!/usr/bin/env bash
# Installs ComputerDive globally into ~/.gemini/config/plugins/computerdive on macOS and Linux
# so ANY user can invoke `/computerdive` across every Antigravity workspace.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
SOURCE_PLUGIN="$PROJECT_ROOT/.agents/plugins/computerdive"
RELEASE_BIN="$PROJECT_ROOT/target/release/computerdive"

TARGET_ROOT="$HOME/.gemini/config/plugins/computerdive"
TARGET_BIN_DIR="$TARGET_ROOT/bin"
TARGET_BIN="$TARGET_BIN_DIR/computerdive"

if [ ! -d "$SOURCE_PLUGIN" ]; then
  echo "Error: Plugin source not found at $SOURCE_PLUGIN" >&2
  exit 1
fi

# 1. Build the Rust release binary automatically if it does not exist yet
if [ ! -x "$RELEASE_BIN" ]; then
  echo "Release binary not found. Building computerdive in release mode..."
  "$SCRIPT_DIR/build-release.sh"
fi

# 2. Copy plugin bundle (skills, rules, manifest, logo)
mkdir -p "$TARGET_ROOT" "$TARGET_BIN_DIR"
cp -R "$SOURCE_PLUGIN"/. "$TARGET_ROOT"/

# 3. Copy standalone Rust executable into the plugin directory
cp "$RELEASE_BIN" "$TARGET_BIN"
chmod +x "$TARGET_BIN"

# 4. Generate portable mcp_config.json pointing to THIS machine's installed binary
cat > "$TARGET_ROOT/mcp_config.json" <<EOF
{
  "mcpServers": {
    "computerdive": {
      "command": "$TARGET_BIN",
      "args": ["serve"],
      "env": {
        "COMPUTERDIVE_OVERLAY": "true",
        "COMPUTERDIVE_FAILSAFE": "true",
        "COMPUTERDIVE_ALLOW_DANGEROUS_HOTKEYS": "false",
        "COMPUTERDIVE_MAX_WIDTH": "1024",
        "COMPUTERDIVE_IMAGE_FORMAT": "jpeg",
        "COMPUTERDIVE_JPEG_QUALITY": "75",
        "COMPUTERDIVE_COMPACT_RESPONSES": "true",
        "COMPUTERDIVE_SKIP_UNCHANGED": "true"
      }
    }
  }
}
EOF

echo ""
echo "ComputerDive installed globally for Antigravity!"
echo "  Plugin:     $TARGET_ROOT"
echo "  Executable: $TARGET_BIN"
echo ""
case "$(uname -s)" in
  Darwin)
    echo "macOS Permissions:"
    echo "  Grant Screen Recording & Accessibility permissions to your terminal / Antigravity"
    echo "  in System Settings -> Privacy & Security."
    ;;
  Linux)
    echo "Linux Notes:"
    echo "  Works natively on X11 (zero C libs needed). For clipboard support install xclip or xsel"
    echo "  (or wl-clipboard + grim on Wayland)."
    ;;
esac
echo ""
echo "Next steps:"
echo "  1. Open Antigravity -> Plugins / Customizations and confirm 'Computerdive' is enabled."
echo "  2. In any chat, type /computerdive followed by your desktop task!"
