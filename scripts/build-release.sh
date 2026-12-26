#!/usr/bin/env bash
# Builds the optimized Rust release binary of ComputerDive on macOS and Linux.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

cd "$PROJECT_ROOT"
cargo build --release
echo "Built: $PROJECT_ROOT/target/release/computerdive"
