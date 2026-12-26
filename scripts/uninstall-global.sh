#!/usr/bin/env bash
# Removes the globally installed ComputerDive plugin from ~/.gemini/config/plugins/computerdive
set -euo pipefail

TARGET_ROOT="$HOME/.gemini/config/plugins/computerdive"

if [ -d "$TARGET_ROOT" ]; then
  rm -rf "$TARGET_ROOT"
  echo "Removed global ComputerDive plugin from $TARGET_ROOT"
else
  echo "Global ComputerDive plugin was not installed at $TARGET_ROOT"
fi
